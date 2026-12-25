//! Ways back into a caller other than the callee's `ret` (llvm_body.rs `come_back` and `jump`):
//! longjmp to an activation that the facts know and to one they don't, a context saved and
//! restored at one call, two stacks that take turns, `pop ecx; jmp ecx`, `pop eax; pop ecx;
//! push eax; jmp X`, and near-misses where a callee must check `[entry_esp]` instead of
//! returning word 0 blindly (`add esp, 4; ret`, `push target; ret`, writing `[esp]` / `[ebp+4]`
//! / `[esp+ecx]`, `push target; jmp callee`, stack switch to another function). Each case is
//! run to its end and compared with the interpreter there, and every host frame left on the way
//! must have counted itself out of the call depth (deusex-web issue 3023).

use crate::facts::ARITH;
use crate::llvm::BodyFacts;
use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{Linked, at, link_predicted, none};
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b, diff, init, interp_until, out};
use iced_x86::code_asm::*;
use runtime::Context;
use std::collections::HashMap;

/// Where a context is saved (a second one 32 bytes on), and where a case notes what it found.
const BUF: u32 = DATA + 0x40;
const RESULT: u32 = DATA + 0x100;

type Res = Result<(), IcedError>;

/// setjmp's work on the context at EDX, as MSVC's: EBP, EBX, EDI, ESI, ESP and the return
/// address. The function returns 0.
fn save(a: &mut CodeAssembler) -> Res {
    a.mov(dword_ptr(edx), ebp)?;
    a.mov(dword_ptr(edx + 4), ebx)?;
    a.mov(dword_ptr(edx + 8), edi)?;
    a.mov(dword_ptr(edx + 12), esi)?;
    a.mov(dword_ptr(edx + 16), esp)?;
    a.mov(ecx, dword_ptr(esp))?;
    a.mov(dword_ptr(edx + 20), ecx)?;
    a.xor(eax, eax)?;
    a.ret()
}

/// longjmp's, with its value in EAX: on where the context was saved, ESP as after the return.
fn restore(a: &mut CodeAssembler) -> Res {
    a.mov(ebp, dword_ptr(edx))?;
    a.mov(ebx, dword_ptr(edx + 4))?;
    a.mov(edi, dword_ptr(edx + 8))?;
    a.mov(esi, dword_ptr(edx + 12))?;
    a.mov(esp, dword_ptr(edx + 16))?;
    a.add(esp, 4)?;
    a.jmp(dword_ptr(edx + 20))
}

/// The start of a function with an EBP frame that saves the other three: its argument (2 in the
/// outermost round, 0 in the innermost) goes to EBX, and values no two rounds share to ESI and
/// EDI.
fn enter_round(a: &mut CodeAssembler) -> Res {
    a.push(ebp)?;
    a.mov(ebp, esp)?;
    a.push(ebx)?;
    a.push(esi)?;
    a.push(edi)?;
    a.mov(ebx, dword_ptr(ebp + 8))?;
    a.lea(esi, dword_ptr(ebx * 8 + 0x11))?;
    a.lea(edi, dword_ptr(ebx + ebx * 2 + 0x22))
}

fn leave_round(a: &mut CodeAssembler) -> Res {
    a.lea(esp, dword_ptr(ebp - 12))?;
    a.pop(edi)?;
    a.pop(esi)?;
    a.pop(ebx)?;
    a.pop(ebp)?;
    a.ret()
}

/// The five registers an activation is known by, to where EDX points.
fn note(a: &mut CodeAssembler) -> Res {
    for (k, r) in [ebx, esi, edi, ebp, esp].into_iter().enumerate() {
        a.mov(dword_ptr(edx + 4 * k as i32), r)?;
    }
    Ok(())
}

fn link(name: &str, funs: Vec<Asm>, facts: BodyFacts) -> Option<Linked> {
    link_predicted(name, funs, vec![], &HashMap::new(), facts, None, &[])
}

/// Function 0 as the trampoline runs it: from its start, and again from wherever it comes back
/// to, until the program is at DONE. Gives how often it was entered.
pub(crate) fn run(l: &mut Linked, prep: impl Fn(&mut Context)) -> usize {
    let reset = |ctx: &mut Context| {
        init(ctx, 2);
        (ctx.depth, ctx.unwinding) = (2, false);
        prep(ctx);
    };
    reset(&mut l.ctx);
    interp_until(&mut l.ctx, CODE, 10_000, Some(DONE)).unwrap();
    let expected = out(&l.ctx, DONE);
    reset(&mut l.ctx);
    let (mut pc, mut times) = (CODE, 0);
    while pc != DONE {
        assert!(times < 10 && (CODE..at(1)).contains(&pc), "{pc:#x}");
        l.ctx.unwinding = false;
        pc = runtime::tcir::enter(&mut l.ctx, pc, CODE, l.m.fns[0]);
        assert_eq!(l.ctx.depth, 2);
        times += 1;
    }
    let bad = diff(&out(&l.ctx, DONE), &expected, ARITH);
    assert!(bad.is_empty(), "{bad:?}");
    times
}

/// The outermost round's argument.
fn two_rounds_down(ctx: &mut Context) {
    let stack = ctx.cpu.regs.esp;
    ctx.memory.write::<u32>(stack + 4, 2);
}

/// The return address of function 0's only call of `callee`.
fn after_call(ctx: &Context, callee: u32) -> u32 {
    let calls = |pc: &u32| {
        let to = ctx.memory.read::<u32>(pc + 1).wrapping_add(pc + 5);
        ctx.memory.read::<u8>(*pc) == 0xe8 && to == callee
    };
    let found: Vec<u32> = (CODE..at(1)).filter(calls).collect();
    assert_eq!(found.len(), 1, "calls of {callee:#x}: {found:x?}");
    found[0] + 5
}

/// setjmp in a loop of the outermost round, and longjmp to it from two rounds further down,
/// three times. The rounds between hand the jump up. The outermost goes on with it, which
/// knows its activation by EBP; without the facts it goes to the trampoline each time.
#[test]
fn a_longjmp_to_an_outer_round() {
    let _serial = crate::tests_exec::serial();
    let funs = || {
        let round = b(|a| {
            let (mut again, mut inner) = (a.create_label(), a.create_label());
            let (mut jump, mut back) = (a.create_label(), a.create_label());
            let mut out = a.create_label();
            enter_round(a)?;
            a.push(3)?;
            a.set_label(&mut again)?;
            a.cmp(ebx, 2)?;
            a.jne(inner)?;
            a.push(BUF)?;
            a.call(at(1) as u64)?;
            a.pop(ecx)?;
            a.test(eax, eax)?;
            a.jnz(back)?;
            a.set_label(&mut inner)?;
            a.test(ebx, ebx)?;
            a.jz(jump)?;
            a.lea(eax, dword_ptr(ebx - 1))?;
            a.push(eax)?;
            a.call(CODE as u64)?;
            a.mov(dword_ptr(RESULT + 0xf0), eax)?;
            a.jmp(out)?;
            a.set_label(&mut jump)?;
            a.mov(edx, BUF)?;
            a.mov(eax, 0x77)?;
            a.call(at(2) as u64)?;
            a.set_label(&mut back)?;
            a.mov(edx, dword_ptr(ebp - 16))?;
            a.shl(edx, 5)?;
            a.add(edx, RESULT)?;
            note(a)?;
            a.mov(dword_ptr(edx + 20), eax)?;
            a.dec(dword_ptr(ebp - 16))?;
            a.jnz(again)?;
            a.set_label(&mut out)?;
            leave_round(a)
        });
        let setjmp = b(|a| {
            a.mov(edx, dword_ptr(esp + 4))?;
            save(a)
        });
        vec![round, setjmp, b(restore)]
    };
    let Some(mut l) = link("body_longjmp_up", funs(), BodyFacts::default()) else {
        return;
    };
    assert_eq!(run(&mut l, two_rounds_down), 4);
    let next = after_call(&l.ctx, at(1));
    let mut facts = BodyFacts::default();
    facts.owners.insert(CODE, [(next, (true, -4))].into());
    let mut l = link("body_longjmp_known", funs(), facts).unwrap();
    assert_eq!(run(&mut l, two_rounds_down), 1);
}

/// One function that saves its caller's context or goes back to one, called at one place: a
/// restore of the outermost round's from two rounds down returns just where that call expects
/// it. The host frame that made the call goes on with the outermost round's registers and
/// returns for it, and the two above find that their callee returned elsewhere.
#[test]
fn a_context_restored_where_it_was_saved() {
    let _serial = crate::tests_exec::serial();
    let round = b(|a| {
        let (mut back, mut out) = (a.create_label(), a.create_label());
        enter_round(a)?;
        // The middle round saves its own context behind the outermost one's.
        a.mov(edx, ebx)?;
        a.and(edx, 1)?;
        a.shl(edx, 5)?;
        a.add(edx, BUF)?;
        a.call(at(1) as u64)?;
        a.test(eax, eax)?;
        a.jnz(back)?;
        a.lea(eax, dword_ptr(ebx - 1))?;
        a.push(eax)?;
        a.call(CODE as u64)?;
        a.mov(dword_ptr(RESULT + 0x40), eax)?;
        a.jmp(out)?;
        a.set_label(&mut back)?;
        a.mov(edx, RESULT)?;
        note(a)?;
        a.set_label(&mut out)?;
        leave_round(a)
    });
    let both = b(|a| {
        let mut again = a.create_label();
        a.test(ebx, ebx)?;
        a.jz(again)?;
        save(a)?;
        a.set_label(&mut again)?;
        a.mov(eax, 0x77)?;
        restore(a)
    });
    let Some(mut l) = link("body_restore_here", vec![round, both], BodyFacts::default()) else {
        return;
    };
    assert_eq!(run(&mut l, two_rounds_down), 1);
    let word = |k: u32| l.ctx.memory.read::<u32>(RESULT + 4 * k);
    assert_eq!((word(0), word(1), word(2)), (2, 0x21, 0x28));
}

/// Two stacks whose owners take turns, both in one loop at one call. It returns where the
/// caller expects it, each time with the other one's registers.
#[test]
fn two_stacks_take_turns() {
    let _serial = crate::tests_exec::serial();
    /// Where the other one's ESP is while it waits, and what it has there.
    const WAITS: u32 = DATA + 0x40;
    const OTHER: u32 = DATA + 0x140;
    let turns = b(|a| {
        let mut again = a.create_label();
        a.mov(ebx, 4)?;
        a.mov(esi, 0x100)?;
        a.set_label(&mut again)?;
        a.add(esi, esi)?;
        a.lea(edi, dword_ptr(edi + esi + 1))?;
        a.call(at(1) as u64)?;
        a.dec(ebx)?;
        a.jnz(again)?;
        a.lea(eax, dword_ptr(esi + edi))?;
        a.ret()
    });
    let switch = b(|a| {
        a.push(ebp)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.mov(ecx, esp)?;
        a.mov(esp, dword_ptr(WAITS))?;
        a.mov(dword_ptr(WAITS), ecx)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.pop(ebp)?;
        a.ret()
    });
    let Some(mut l) = link("body_two_stacks", vec![turns, switch], BodyFacts::default()) else {
        return;
    };
    let next = after_call(&l.ctx, at(1));
    let prep = |ctx: &mut Context| {
        // EDI, ESI, EBX (it has more turns left than this one, which so ends first), EBP.
        for (k, w) in (0..).zip([7, 0x5000, 9, 0xb0b, next, 0x7777]) {
            ctx.memory.write::<u32>(OTHER + 4 * k, w);
        }
        ctx.memory.write::<u32>(WAITS, OTHER);
    };
    assert_eq!(run(&mut l, prep), 1);
}

/// `pop ecx; jmp ecx` is a return, flags and all, for a caller here and for the one who entered
/// from Rust; one that goes elsewhere is a jump.
#[test]
fn a_return_by_jump() {
    let _serial = crate::tests_exec::serial();
    let funs = |further: u32| {
        let caller = b(|a| {
            a.push(eax)?;
            a.call(at(1) as u64)?;
            a.adc(eax, ecx)?;
            a.pop(edx)?;
            a.pop(ecx)?;
            a.jmp(ecx)
        });
        let callee = b(move |a| {
            a.pop(ecx)?;
            a.add(ecx, further)?;
            a.add(eax, 5)?;
            a.jmp(ecx)
        });
        vec![caller, callee]
    };
    if let Some(mut l) = link("body_jump_returns", funs(0), BodyFacts::default()) {
        l.run(DONE, none);
    }
    // `adc eax, ecx` is two bytes long.
    if let Some(mut l) = link("body_jump_elsewhere", funs(2), BodyFacts::default()) {
        let next = after_call(&l.ctx, at(1)) + 2;
        l.run(next, none);
    }
}

/// `pop eax; pop ecx; push eax; jmp X` strips one stack argument and tail-jumps to X with the
/// same return address at the new ESP: ends in one entry with `unwinding` false.
#[test]
fn pop_arg_tail_jump_ends_in_one_entry() {
    let _serial = crate::tests_exec::serial();
    let thunk = b(|a| {
        a.pop(eax)?;
        a.pop(ecx)?;
        a.push(eax)?;
        a.jmp(at(1) as u64)
    });
    let target = b(|a| {
        a.add(eax, ecx)?;
        a.ret()
    });
    let Some(mut l) = link(
        "body_pop_arg_tail",
        vec![thunk, target],
        BodyFacts::default(),
    ) else {
        return;
    };
    assert_eq!(run(&mut l, two_rounds_down), 1);
    assert!(!l.ctx.unwinding);
}

/// Near-misses for word 0 = normal return (design2-03-code-size §6 cases 8–9):
/// 1. `add esp, 4; ret` pops the caller's return address and returns to the grandparent.
/// 2. `push target; ret` jumps via return without popping the caller's return address.
/// 3. Callee overwriting `[esp]`, `[ebp+4]`, or `[esp + ecx]` must not return word 0 blindly.
/// 4. `push other_pc; jmp target` and `mov [esp], other_pc; jmp target` must not tail-call.
/// 5. Stack switch to a different return address must leave to that address, not continue.
#[test]
fn return_word_zero_near_misses() {
    let _serial = crate::tests_exec::serial();

    // 1. `add esp, 4; ret`: callee discards its own return address and returns to grandparent.
    {
        let outer = b(|a| {
            a.call(at(1) as u64)?;
            a.add(eax, 0x10)?;
            a.ret()
        });
        let middle = b(|a| {
            a.call(at(2) as u64)?;
            // Must NOT run: callee skips middle and returns directly to outer!
            a.mov(eax, 0xdead)?;
            a.ret()
        });
        let dropper = b(|a| {
            a.mov(eax, 0x22)?;
            a.add(esp, 4)?;
            a.ret()
        });
        let Some(mut l) = link(
            "near_miss_add_esp_ret",
            vec![outer, middle, dropper],
            BodyFacts::default(),
        ) else {
            return;
        };
        // dropper must check %entry_ret (not proved normal_ret).
        assert!(l.text[2].contains("%entry_ret"), "{}", l.text[2]);
        assert_eq!(run(&mut l, none), 2);
    }

    // 2. `push target; ret` thunk.
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.add(eax, 7)?;
            a.ret()
        });
        let thunk = b(|a| {
            a.add(eax, 3)?;
            a.push(at(2))?;
            a.ret()
        });
        let target = b(|a| {
            a.xor(eax, 0x55)?;
            a.ret()
        });
        let Some(mut l) = link(
            "near_miss_push_ret",
            vec![caller, thunk, target],
            BodyFacts::default(),
        ) else {
            return;
        };
        assert!(l.text[1].contains("%entry_ret"), "{}", l.text[1]);
        // target IS proved normal_ret (no %entry_ret load in tr_).
        assert!(!l.text[2].contains("%entry_ret"), "{}", l.text[2]);
        // thunk must leave to target (at(2)) rather than returning word 0 to caller!
        l.run(at(2), none);
    }

    // 3a. Callee overwriting `[ebp+4]` (its own return address through EBP).
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.ret()
        });
        let writer = b(|a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.mov(dword_ptr(ebp + 4), DATA)?;
            a.pop(ebp)?;
            a.ret()
        });
        let Some(mut l) = link(
            "near_miss_write_ebp4",
            vec![caller, writer],
            BodyFacts::default(),
        ) else {
            return;
        };
        assert!(l.text[1].contains("%entry_ret"), "{}", l.text[1]);
        l.run(DATA, none);
    }

    // 3b. Callee overwriting `[esp + ecx]` (indexed stack store hitting return slot when ecx == 0).
    {
        let caller = b(|a| {
            a.xor(ecx, ecx)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let writer = b(|a| {
            a.mov(dword_ptr(esp + ecx), DATA)?;
            a.ret()
        });
        let Some(mut l) = link(
            "near_miss_write_esp_idx",
            vec![caller, writer],
            BodyFacts::default(),
        ) else {
            return;
        };
        assert!(l.text[1].contains("%entry_ret"), "{}", l.text[1]);
        l.run(DATA, none);
    }

    // 4. `push other_pc; jmp target` must NOT tail-call target as if returning to caller.
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.mov(eax, 0xbad)?;
            a.ret()
        });
        let jumper = b(|a| {
            a.push(DATA)?;
            a.jmp(at(2) as u64)
        });
        let target = b(|a| {
            a.add(eax, 1)?;
            a.ret()
        });
        let Some(mut l) = link(
            "near_miss_push_jmp",
            vec![caller, jumper, target],
            BodyFacts::default(),
        ) else {
            return;
        };
        assert!(l.text[1].contains("%entry_ret"), "{}", l.text[1]);
        // jumper must leave with EXIT_JUMP | at(2) rather than tail-calling target and letting
        // target return word 0 directly into caller!
        l.run(at(2), none);
    }

    // 5. Stack switch whose other stack returns to a DIFFERENT address (DATA) must not continue.
    {
        const OTHER: u32 = DATA + 0x140;
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.mov(eax, 0xbad)?;
            a.ret()
        });
        let switcher = b(|a| {
            a.mov(esp, OTHER)?;
            a.ret()
        });
        let Some(mut l) = link(
            "near_miss_stack_switch_diff",
            vec![caller, switcher],
            BodyFacts::default(),
        ) else {
            return;
        };
        assert!(l.text[1].contains("%entry_ret"), "{}", l.text[1]);
        l.run(DATA, |ctx| {
            ctx.memory.write::<u32>(OTHER, DATA);
        });
    }
}

/// Ordinary functions (leaves, frame-pointer callers, recursion) ARE proved normal_ret: no
/// `%entry_ret` load in their primary body. Calls to closed callees omit both the post-call
/// `word == 0` compare (Step 4) and the unread return-address store (Step 6), while calls to
/// non-closed `normal_ret` callees (like recursive functions with attention polls) keep both.
#[test]
fn proved_normal_returns_omit_entry_ret() {
    let _serial = crate::tests_exec::serial();
    let caller = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(eax)?;
        a.call(at(1) as u64)?;
        a.call(at(2) as u64)?;
        a.pop(ecx)?;
        a.add(eax, ecx)?;
        a.pop(ebp)?;
        a.ret()
    });
    let leaf = b(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(eax, 3)?;
        a.ret()
    });
    let rec = b(|a| {
        let mut done = a.create_label();
        a.and(ecx, 3)?;
        a.test(ecx, ecx)?;
        a.jz(done)?;
        a.dec(ecx)?;
        a.call(at(2) as u64)?;
        a.inc(eax)?;
        a.set_label(&mut done)?;
        a.ret()
    });
    let Some(mut l) = link(
        "proved_normal_ret",
        vec![caller, leaf, rec],
        BodyFacts::default(),
    ) else {
        return;
    };
    assert!(!l.text[0].contains("%entry_ret"), "{}", l.text[0]);
    assert!(!l.text[1].contains("%entry_ret"), "{}", l.text[1]);
    assert!(!l.text[2].contains("%entry_ret"), "{}", l.text[2]);
    // Only the call to recursive (polled, non-closed) `at(2)` keeps a post-call compare in
    // `@tr_1000` (and in `@tm_1000`); the call to closed `at(1)` omits it in both.
    let primary = &l.text[0][..l.text[0].find("@tm_1000(").unwrap_or(l.text[0].len())];
    assert_eq!(
        primary.matches("here = icmp eq i64 %").count(),
        1,
        "{primary}"
    );
    assert!(!l.text[0].contains("tcir_cold"), "{}", l.text[0]);
    l.run(DONE, none);
}

/// Code-Size Step 4 (drop post-call compares on closed callees) & Step 6 (elide unread
/// return-address stores): positive cases (leaf, acyclic closed chain, stdcall `ret 8`) and
/// every near-miss from design2-03-code-size §6 case 8.
#[test]
fn closed_callees_and_unread_return_address_stores() {
    let _serial = crate::tests_exec::serial();

    // 1. Positive: acyclic closed chain (caller -> mid -> leaf) + stdcall `ret 8`:
    //    ZERO post-call compares and ZERO return-address stores!
    {
        let caller = b(|a| {
            a.push(eax)?;
            a.push(ecx)?;
            a.call(at(1) as u64)?;
            a.add(eax, 5)?;
            a.ret()
        });
        let mid = b(|a| {
            a.mov(edx, dword_ptr(esp + 4))?;
            a.push(edx)?;
            a.call(at(2) as u64)?;
            a.pop(edx)?;
            a.add(eax, dword_ptr(esp + 8))?;
            a.ret_1(8)
        });
        let leaf = b(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.imul_3(eax, eax, 3)?;
            a.ret()
        });
        let Some(mut l) = link(
            "step4_step6_closed_chain",
            vec![caller, mid, leaf],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            !l.text[0].contains("here = icmp eq i64"),
            "closed callee should drop post-call compare:\n{}",
            l.text[0]
        );
        assert!(
            !l.text[1].contains("here = icmp eq i64"),
            "closed leaf should drop post-call compare:\n{}",
            l.text[1]
        );
        assert!(
            !l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "unread return-address store should be elided:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 2. Near-miss: callee reads `[esp]` directly (`mov eax, [esp]; ret`) — closed for Step 4,
    //    MUST keep `push_return` store for Step 6!
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.add(eax, 1)?;
            a.ret()
        });
        let reader = b(|a| {
            a.mov(eax, dword_ptr(esp))?;
            a.ret()
        });
        let Some(mut l) = link(
            "step6_near_miss_read_ret",
            vec![caller, reader],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            !l.text[0].contains("here = icmp eq i64"),
            "closed reader still drops post-call compare:\n{}",
            l.text[0]
        );
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "callee reading [esp] MUST keep return-address store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 3. Near-miss: `call $+5; pop eax` (PIC get-PC thunk reading its own return address).
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.xor(eax, 0x1234)?;
            a.ret()
        });
        let getpc = b(|a| {
            a.pop(eax)?;
            a.jmp(eax)
        });
        let Some(mut l) = link(
            "step6_near_miss_getpc",
            vec![caller, getpc],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "get-PC thunk MUST keep return-address store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 4. Near-miss: linked-in setjmp-like callee storing `[esp]` through a pointer arg.
    {
        let caller = b(|a| {
            a.mov(edx, BUF)?;
            a.call(at(1) as u64)?;
            a.mov(eax, dword_ptr(BUF + 20))?;
            a.ret()
        });
        let setjmp_like = b(save);
        let Some(mut l) = link(
            "step6_near_miss_setjmp_store",
            vec![caller, setjmp_like],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "setjmp-like callee MUST keep return-address store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 5. Near-miss: callee reads `[esp + ecx]` (indexed stack load that may hit `[entry_esp]`).
    {
        let caller = b(|a| {
            a.xor(ecx, ecx)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let idx_read = b(|a| {
            a.mov(eax, dword_ptr(esp + ecx))?;
            a.ret()
        });
        let Some(mut l) = link(
            "step6_near_miss_idx_read",
            vec![caller, idx_read],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "indexed stack read MUST keep return-address store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 6. Near-miss: callee `mid` calls `inner` with `d == 0`, and `inner` reads `[esp + 4]`
    //    which IS `mid`'s return address! `caller -> mid` MUST keep its return-address store!
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.ret()
        });
        let mid = b(|a| {
            a.call(at(2) as u64)?;
            a.ret()
        });
        let inner = b(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.ret()
        });
        let Some(mut l) = link(
            "step6_near_miss_nested_arg_reads_caller_ret",
            vec![caller, mid, inner],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "nested call reading outer return slot as arg0 MUST keep outer return store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 7. Near-miss: callee tail-jumps to a reader of `[esp]` — caller MUST keep store!
    {
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.ret()
        });
        let forwarder = b(|a| a.jmp(at(2) as u64));
        let reader = b(|a| {
            a.mov(eax, dword_ptr(esp))?;
            a.ret()
        });
        let Some(mut l) = link(
            "step6_near_miss_tail_reader",
            vec![caller, forwarder, reader],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "tail-jump to [esp] reader MUST keep return-address store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }

    // 8. Near-miss: callee with `DivError` (can fault/unwind) is NOT closed — MUST keep both
    //    post-call compare and return-address store!
    {
        let caller = b(|a| {
            a.mov(ecx, 3)?;
            a.call(at(1) as u64)?;
            a.ret()
        });
        let divider = b(|a| {
            a.xor(edx, edx)?;
            a.div(ecx)?;
            a.ret()
        });
        let Some(mut l) = link(
            "step4_near_miss_div",
            vec![caller, divider],
            BodyFacts::default(),
        ) else {
            return;
        };
        let next0 = after_call(&l.ctx, at(1));
        assert!(
            l.text[0].contains("here = icmp eq i64"),
            "DivError callee MUST keep post-call compare:\n{}",
            l.text[0]
        );
        assert!(
            l.text[0].contains(&format!("store i32 {},", next0 as i32)),
            "DivError callee MUST keep return-address store:\n{}",
            l.text[0]
        );
        l.run(DONE, none);
    }
}
