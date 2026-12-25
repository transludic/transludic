//! The rare ways through a call whose targets a profile predicted (llvm_body.rs
//! `call_predicted`): a callee that doesn't return to it (an exception's unwinding, a longjmp),
//! two predicted targets, flags that go through it, and code entered right after it. Compared
//! with the interpreter: every register, xmm and x87 register, the flags, memory, and what the
//! runtime reads of the way out (deusex-web issue 3023).

use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{Linked, at, link_predicted};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, Fun, Hooks, WVALS, assemble, b, check_linked_call, check_predicted, fun,
};
use iced_x86::code_asm::*;
use iced_x86::{IcedError, Mnemonic};
use runtime::Context;
use std::collections::HashMap;

/// Where the caller reads the target, and where the callee is told to go instead of returning.
const TARGET: u32 = DATA + 0x60;
const AWAY: u32 = DATA + 0x64;

/// Functions 1 and 2 are predicted, 3 is lowered and isn't, 4 stayed in Rust mode.
fn linked(name: &str, funs: Vec<Asm>, rust: Vec<Asm>) -> Option<Linked> {
    let (none, facts) = (HashMap::new(), Default::default());
    let l = link_predicted(name, funs, rust, &none, facts, None, &[at(1), at(2)])?;
    // Both are called by their bodies in the function that makes the call.
    for k in [1, 2] {
        let direct = format!("@tr_{:x}(", at(k));
        let calls = (l.text[0].lines()).filter(|l| l.contains(" call ") && l.contains(&direct));
        assert_eq!(calls.count(), 1, "{name}: {}", l.text[0]);
    }
    Some(l)
}

/// From `entry` to `end`, with each target, from many registers. Of the four only function 4,
/// and 3 where it isn't predicted, may need the runtime.
fn run(l: &mut Linked, entry: u32, end: u32, away: u32, prep: &dyn Fn(&mut Context)) {
    for k in 1..=4 {
        for (i, v) in WVALS.into_iter().enumerate() {
            let stepped = check_linked_call(&mut l.ctx, &l.m, entry, end, |ctx| {
                let r = &mut ctx.cpu.regs;
                (r.eax, r.ecx, r.edx) = (v, WVALS[(i + 5) % 16], WVALS[(i + 11) % 16]);
                (r.ebx, r.ebp) = (v.rotate_left(9), !v);
                ctx.memory.write::<u32>(TARGET, at(k));
                ctx.memory.write::<u32>(AWAY, away);
                prep(ctx);
            });
            assert!(!stepped || k > 2, "function {k} ran in the interpreter");
        }
    }
}

/// The caller of these tests, with values in every kind of register before and after the call.
/// The callee changes what it likes.
fn caller() -> Asm {
    b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ecx)?;
        a.movups(xmm1, xmmword_ptr(esi))?;
        a.fld(qword_ptr(esi + 0x10))?;
        a.cmp(eax, edx)?;
        a.call(dword_ptr(TARGET))?;
        a.adc(eax, ebx)?;
        a.movups(xmmword_ptr(edi + 0x20), xmm1)?;
        a.fstp(qword_ptr(edi))?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    })
}

/// The first `of` in `caller`, and what is behind it.
fn find(of: Mnemonic) -> (u32, u32) {
    let code = assemble(&caller(), CODE, "caller");
    let i = iced_x86::Decoder::with_ip(32, &code, CODE as u64, 0)
        .into_iter()
        .find(|i| i.mnemonic() == of)
        .unwrap();
    (i.ip32(), i.next_ip32())
}

/// The address behind the call in `caller`.
fn behind() -> u32 {
    find(Mnemonic::Call).1
}

/// Four callees that each do `ends` with their own registers changed; the last is Rust mode's.
fn callees(ends: fn(&mut CodeAssembler) -> Result<(), IcedError>) -> [Asm; 4] {
    [1, 2, 3, 4].map(|k| {
        b(move |a| {
            a.imul_3(ebx, ecx, 2 * k + 1)?;
            a.lea(edx, dword_ptr(eax + k))?;
            a.add(eax, ebx)?;
            ends(a)
        })
    })
}

/// A callee that puts another address in the place of its return address: the caller is left
/// there, with everything in the state, whichever the target.
#[test]
fn a_predicted_callee_returns_elsewhere() {
    let _serial = crate::tests_exec::serial();
    let [one, two, three, rust] = callees(|a| {
        a.mov(ecx, dword_ptr(AWAY))?;
        a.mov(dword_ptr(esp), ecx)?;
        a.ret()
    });
    let funs = vec![caller(), one, two, three];
    let Some(mut l) = linked("predicted_elsewhere", funs, vec![rust]) else {
        return;
    };
    run(&mut l, CODE, DATA, DATA, &|_| {});
    // The caller's own next instruction is a return like any other.
    run(&mut l, CODE, DONE, behind(), &|_| {});
}

/// The same from one call deeper: the callee of the predicted function takes its caller's return
/// address away, so the predicted function returns elsewhere; and a longjmp from there, past the
/// predicted function to the instruction behind the predicted call.
#[test]
fn a_redirect_from_below_a_predicted_callee() {
    let _serial = crate::tests_exec::serial();
    const INNER: u32 = at(5);
    let through = |k: i32| {
        b(move |a| {
            a.lea(ebx, dword_ptr(ebx + ecx * 2 + k))?;
            a.call(INNER as u64)?;
            a.sub(eax, k)?;
            a.ret()
        })
    };
    let returns = || {
        b(|a| {
            a.mov(ecx, dword_ptr(AWAY))?;
            a.mov(dword_ptr(esp + 4), ecx)?;
            a.add(eax, edx)?;
            a.ret()
        })
    };
    let jumps = || {
        b(|a| {
            a.mov(ecx, dword_ptr(AWAY))?;
            a.add(eax, edx)?;
            // The two return addresses go.
            a.lea(esp, dword_ptr(esp + 8))?;
            a.jmp(ecx)
        })
    };
    for (mk_inner, next) in [(&returns as &dyn Fn() -> Asm, false), (&jumps, true)] {
        // Function 4 here is lowered too: function 5 comes behind the four.
        let mk_funs = || {
            vec![
                caller(),
                through(1),
                through(2),
                through(3),
                through(4),
                mk_inner(),
            ]
        };
        let Some(mut l) = linked("predicted_below", mk_funs(), vec![]) else {
            return;
        };
        run(&mut l, CODE, DATA, DATA, &|_| {});
        if next {
            // Without owner facts, a longjmp from two calls down unwinds to `behind()`.
            run(&mut l, CODE, behind(), behind(), &|_| {});
            // With owner facts, `caller` resumes locally at `behind()` and finishes cleanly.
            let mut facts = crate::llvm::BodyFacts::default();
            facts.owners.insert(CODE, [(behind(), (true, -4))].into());
            let mut l = link_predicted(
                "predicted_below_owner",
                mk_funs(),
                vec![],
                &HashMap::new(),
                facts,
                None,
                &[at(1), at(2)],
            )
            .unwrap();
            run(&mut l, CODE, DONE, behind(), &|_| {});
        }
    }
}

/// The flags go into the callee, and the ones it returns with come back, by whichever way the
/// target is called.
#[test]
fn flags_cross_a_predicted_call() {
    let _serial = crate::tests_exec::serial();
    let [one, two, three, rust] = [1, 2, 3, 4].map(|k| {
        b(move |a| {
            a.sbb(ecx, k)?;
            a.add(eax, ecx)?;
            a.ret()
        })
    });
    let funs = vec![caller(), one, two, three];
    let Some(mut l) = linked("predicted_flags", funs, vec![rust]) else {
        return;
    };
    run(&mut l, CODE, DONE, 0, &|_| {});
}

/// The caller entered behind the predicted call, as the trampoline does when the call was
/// refused at the depth bound and made there: with the flags the callee returned.
#[test]
fn entered_behind_a_predicted_call() {
    let _serial = crate::tests_exec::serial();
    let [one, two, three, rust] = callees(|a| a.ret());
    let funs = vec![caller(), one, two, three];
    let Some(mut l) = linked("predicted_resumed", funs, vec![rust]) else {
        return;
    };
    let next = behind();
    for carry in [false, true] {
        run(&mut l, next, DONE, 0, &|ctx| {
            // The caller's frame, as it is after the call.
            ctx.push32(0x1234_5678); // its ebp
            ctx.cpu.regs.ebp = ctx.cpu.regs.esp;
            ctx.push32(0x9abc_def0); // its ecx
            ctx.cpu.fpu.push(1.25);
            ctx.cpu.flags.set(runtime::Flags::CF, carry);
        });
    }
}

/// All of it once more with every function in one module, here and as wasm (tcexec_wasm.sh with
/// this test's name): normal returns, returns and jumps elsewhere, the flags, and the caller
/// entered behind the call.
#[test]
fn predicted_calls_as_wasm() {
    let target = |k: usize| at(1 + k as u32 % 4);
    let [one, two, three, four] = callees(|a| {
        let mut back = a.create_label();
        a.mov(ecx, dword_ptr(AWAY))?;
        a.jecxz(back)?;
        a.mov(dword_ptr(esp), ecx)?;
        a.set_label(&mut back)?;
        a.adc(ebx, eax)?;
        a.ret()
    });
    let cases = [
        Fun {
            leaves: true,
            ..fun("the caller", caller(), vec![])
        },
        fun("predicted", one, vec![]),
        fun("predicted too", two, vec![]),
        fun("not predicted", three, vec![]),
        fun("not predicted either", four, vec![]),
    ];
    // Elsewhere: the caller's own end, as a handler there would be, with its frame.
    let end = find(Mnemonic::Fstp).0;
    let prep = move |k: usize, ctx: &mut Context| {
        ctx.memory.write::<u32>(TARGET, target(k));
        // Of the caller's runs every other group of four; a callee alone returns to its caller.
        let away = if k / 4 % 2 == 1 { end } else { 0 };
        ctx.memory.write::<u32>(AWAY, away);
    };
    let hooks = Hooks {
        prep: &prep,
        ..Hooks::none()
    };
    check_predicted(
        "predicted_exits",
        &cases,
        &[(CODE, vec![at(1), at(2)])],
        32,
        &hooks,
    );
}
