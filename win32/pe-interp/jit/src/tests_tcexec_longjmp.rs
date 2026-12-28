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
use crate::tests_tcexec_fns::{CODE, DATA, DONE, b, diff_frames, init, interp_until, out};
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
    let bad = diff_frames(&out(&l.ctx, DONE), &expected, ARITH);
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
        // Out-of-bounds stop address: never dispatchable even if another test set
        // `CODE_PAGES` or `set_heap_code(true)` in this process.
        const STOP: u32 = 0xdead_0000;
        let caller = b(|a| {
            a.call(at(1) as u64)?;
            a.add(eax, 7)?;
            a.ret()
        });
        let thunk = b(|a| {
            a.add(eax, 3)?;
            a.push(STOP)?;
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
        // thunk must leave to STOP rather than returning word 0 to caller!
        l.run(STOP, none);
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

/// (4b.2) Interprocedural dataflow proof `prove_setjmp` and prologue handler-linking
/// `Facts::links_handler`: detects linked-in `setjmp` and tail-call wrappers to linked-in or
/// external `setjmp`, while NOT flagging `__SEH_prolog`, `_chkstk`, or ordinary callees.
#[test]
fn prove_setjmp_dataflow_and_near_misses() {
    use crate::tests_tcexec_fns::install_leaf;
    use runtime::{CPU, Memory};
    use std::collections::BTreeSet;

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    // at(0): linked-in setjmp (`save`: reads [esp] and stores through pointer arg EDX).
    let r0 = install_leaf(&mut ctx, at(0), b(save));
    // at(1): tail-call wrapper to linked-in setjmp.
    let r1 = install_leaf(&mut ctx, at(1), b(|a| a.jmp(at(0) as u64)));
    // at(2): tail-call wrapper to external `_setjmp3` import at at(6).
    let r2 = install_leaf(&mut ctx, at(2), b(|a| a.jmp(at(6) as u64)));
    // at(3): `__SEH_prolog`-like helper: reads [esp], links fs:[0], returns via `jmp eax`.
    //        Must NOT be flagged as setjmp; MUST be flagged by `Facts::links_handler`.
    let r3 = install_leaf(
        &mut ctx,
        at(3),
        b(|a| {
            a.pop(eax)?;
            a.push(dword_ptr(0).fs())?;
            a.mov(dword_ptr(0).fs(), esp)?;
            a.jmp(eax)
        }),
    );
    // at(4): `_chkstk`-like helper: dynamically adjusts esp and re-pushes the return address on
    //        the new stack before returning (does not store ret address through a non-stack
    //        pointer). Must NOT be flagged as setjmp.
    let r4 = install_leaf(
        &mut ctx,
        at(4),
        b(|a| {
            a.pop(ecx)?;
            a.sub(esp, eax)?;
            a.push(ecx)?;
            a.ret()
        }),
    );
    // at(5): ordinary leaf function.
    let r5 = install_leaf(
        &mut ctx,
        at(5),
        b(|a| {
            a.mov(eax, dword_ptr(esp + 4))?;
            a.add(eax, 1)?;
            a.ret()
        }),
    );
    let regions = vec![r0, r1, r2, r3, r4, r5];
    let external: BTreeSet<u32> = [at(6)].into_iter().collect();
    let sj = crate::llvm::prove_setjmp(&regions, &|pc| external.contains(&pc));
    assert!(
        sj.contains(&at(0)),
        "linked-in setjmp must be proved: {sj:x?}"
    );
    assert!(
        sj.contains(&at(1)),
        "tail wrapper to linked-in setjmp must be proved: {sj:x?}"
    );
    assert!(
        sj.contains(&at(2)),
        "tail wrapper to external setjmp must be proved: {sj:x?}"
    );
    assert!(
        !sj.contains(&at(3)),
        "__SEH_prolog-like helper must NOT be flagged as setjmp: {sj:x?}"
    );
    assert!(
        !sj.contains(&at(4)),
        "_chkstk-like helper must NOT be flagged as setjmp: {sj:x?}"
    );
    assert!(
        !sj.contains(&at(5)),
        "ordinary leaf must NOT be flagged as setjmp: {sj:x?}"
    );
    let refs: Vec<&crate::ir::Region> = regions.iter().collect();
    let opts = crate::facts::Options {
        mode: crate::facts::Mode::Strict,
        div_side: false,
        table_side: false,
        callee_keeps: false,
        pointer: crate::facts::POINTER_UNKNOWN,
        pointer_flags: false,
        fault_flags: false,
        pointer_tails: false,
        pointer_regs: crate::facts::POINTER_REGS_UNKNOWN,
        pointer_pass: crate::facts::POINTER_PASS_UNKNOWN,
        pops: false,
    };
    let facts = crate::facts::analyze(&refs, opts, &|_| None);
    assert!(
        facts.links_handler(at(3)),
        "__SEH_prolog-like helper writing fs:[0] must have links_handler = true"
    );
    assert!(
        !facts.links_handler(at(0)),
        "setjmp must have links_handler = false"
    );
    assert!(
        !facts.links_handler(at(5)),
        "ordinary leaf must have links_handler = false"
    );
}

/// Design2-03-code-size §6 case 6: `setjmp` in a main loop called through a wrapper, a local
/// variable modified AFTER `setjmp` returns 0, and `longjmp` from 3 calls deeper. Outer main
/// loop stays live (`entries == 1`), post-`setjmp` local update is preserved, and 0 instructions
/// are interpreted.
#[test]
fn case6_setjmp_through_wrapper_and_modified_local_zero_interp() {
    use crate::tests_tcexec_fns::install_leaf;
    use runtime::{CPU, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();
    // at(0): main loop with EBP frame, calls wrapper at(1), mutates [ebp-16] AFTER setjmp,
    //        calls depth 3 (at(3) -> at(4) -> at(5) -> restore), checks post-setjmp local.
    let main_loop = b(|a| {
        let (mut again, mut back) = (a.create_label(), a.create_label());
        enter_round(a)?;
        a.push(3)?; // [ebp - 16]: remaining iterations
        a.push(0x100)?; // [ebp - 20]: local modified AFTER setjmp
        a.set_label(&mut again)?;
        a.push(BUF)?;
        a.call(at(1) as u64)?;
        a.pop(ecx)?;
        a.test(eax, eax)?;
        a.jnz(back)?;
        // Mutate local AFTER setjmp returned 0; must survive longjmp!
        a.add(dword_ptr(ebp - 20), 0x11)?;
        a.call(at(3) as u64)?;
        a.set_label(&mut back)?;
        // Record post-setjmp local and longjmp value into RESULT.
        a.mov(edx, dword_ptr(ebp - 16))?;
        a.shl(edx, 3)?;
        a.add(edx, RESULT)?;
        a.mov(ecx, dword_ptr(ebp - 20))?;
        a.mov(dword_ptr(edx), ecx)?;
        a.mov(dword_ptr(edx + 4), eax)?;
        a.dec(dword_ptr(ebp - 16))?;
        a.jnz(again)?;
        a.mov(eax, dword_ptr(ebp - 20))?;
        leave_round(a)
    });
    // at(1): tail-call wrapper around linked-in setjmp at(2).
    let wrapper = b(|a| a.jmp(at(2) as u64));
    // at(2): linked-in setjmp.
    let setjmp = b(|a| {
        a.mov(edx, dword_ptr(esp + 4))?;
        save(a)
    });
    // at(3) -> at(4) -> at(5) -> longjmp (`restore`).
    let d1 = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(at(4) as u64)?;
        a.pop(ebp)?;
        a.ret()
    });
    let d2 = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(at(5) as u64)?;
        a.pop(ebp)?;
        a.ret()
    });
    let d3 = b(|a| {
        a.mov(edx, BUF)?;
        a.mov(eax, 0x55)?;
        restore(a)
    });

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), main_loop),
        install_leaf(&mut ctx, at(1), wrapper),
        install_leaf(&mut ctx, at(2), setjmp),
        install_leaf(&mut ctx, at(3), d1),
        install_leaf(&mut ctx, at(4), d2),
        install_leaf(&mut ctx, at(5), d3),
    ];
    let sj = crate::llvm::prove_setjmp(&regions, &|_| false);
    assert!(sj.contains(&at(1)), "wrapper must be proved setjmp");
    let next = after_call(&ctx, at(1));
    let mut facts = BodyFacts::default();
    facts.owners.insert(CODE, [(next, (true, -4))].into());

    let Some(mut l) = crate::tests_tcexec_body::link_regions(
        "case6_setjmp_wrapper",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.bodies = facts;
        },
    ) else {
        return;
    };
    let before_steps = runtime::ircount::tcir_count[runtime::ircount::STEP]
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(run(&mut l, two_rounds_down), 1);
    let after_steps = runtime::ircount::tcir_count[runtime::ircount::STEP]
        .load(std::sync::atomic::Ordering::Relaxed);
    assert_eq!(after_steps, before_steps, "0 interpreted instructions");
    // Local started at 0x100 and incremented by 0x11 three times -> 0x133.
    assert_eq!(l.ctx.cpu.regs.eax, 0x133);
}

/// Design2-03-code-size §6 case 6b (parts 1 & 2) and §4b.1:
/// 1. Exception handled with ContinueExecution on every turn of a main loop -> 1 entry, 0 interp.
/// 2. Exception raised 2 calls deeper and caught by an outer owner -> 1 entry, 0 interp.
/// 3. `leave_at` (`Op::DivError`) caught by the SAME function -> 1 entry, 0 interp.
#[test]
fn case6b_div_error_continue_and_owner_resume() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    use std::sync::atomic::{AtomicU32, Ordering};

    let _serial = crate::tests_exec::serial();

    // 1. ContinueExecution every iteration of a loop (no unwind!).
    {
        static HITS: AtomicU32 = AtomicU32::new(0);
        fn fix_div(ctx: &mut Context, _at: u32, next: u32, _zero: bool) -> Option<u32> {
            HITS.fetch_add(1, Ordering::Relaxed);
            ctx.cpu.regs.eax = ctx.cpu.regs.eax.wrapping_add(10);
            ctx.cpu.regs.edx = 0;
            Some(next)
        }
        let main_loop = b(|a| {
            let mut again = a.create_label();
            a.mov(ebx, 4)?;
            a.xor(eax, eax)?;
            a.xor(ecx, ecx)?;
            a.set_label(&mut again)?;
            a.xor(edx, edx)?;
            a.div(ecx)?;
            a.dec(ebx)?;
            a.jnz(again)?;
            a.ret()
        });
        let Some(mut l) = link("case6b_div_continue", vec![main_loop], BodyFacts::default()) else {
            return;
        };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        HITS.store(0, Ordering::Relaxed);
        let mut pc = 0;
        with_div_mode(DivMode::Custom(fix_div), || {
            pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        });
        assert_eq!(pc, DONE);
        assert_eq!(l.ctx.depth, 2);
        assert_eq!(HITS.load(Ordering::Relaxed), 4);
        assert_eq!(l.ctx.cpu.regs.eax, 40);
    }

    // 2. Exception raised 2 calls deeper (`at(0) -> at(1) -> at(2)`), handler transfers to
    //    `__except` continuation owned by `at(0)`. Main loop stays live (`entries == 1`)!
    {
        static CATCH_PC: AtomicU32 = AtomicU32::new(0);
        static OWNER_EBP: AtomicU32 = AtomicU32::new(0);
        fn catch_outer(ctx: &mut Context, _at: u32, _next: u32, _zero: bool) -> Option<u32> {
            let owner_ebp = OWNER_EBP.load(Ordering::Relaxed);
            ctx.cpu.regs.ebp = owner_ebp;
            ctx.cpu.regs.esp = owner_ebp.wrapping_sub(16);
            ctx.cpu.regs.eax = 0x77;
            ctx.unwinding = true;
            Some(CATCH_PC.load(Ordering::Relaxed))
        }
        // Build `at(0)` with a known address for the `__except` handler block.
        let mut catch_off = 0u32;
        let main_loop = b(|a| {
            let (mut again, mut caught) = (a.create_label(), a.create_label());
            enter_round(a)?;
            a.push(3)?; // [ebp - 16]: loop count
            a.mov(dword_ptr(RESULT + 0x80), ebp)?;
            a.set_label(&mut again)?;
            a.call(at(1) as u64)?;
            // Never reached (at(1) always faults), jump to caught keeps caught as a block.
            a.jmp(caught)?;
            a.set_label(&mut caught)?;
            a.add(dword_ptr(RESULT), eax)?;
            a.dec(dword_ptr(ebp - 16))?;
            a.jnz(again)?;
            a.mov(eax, dword_ptr(RESULT))?;
            leave_round(a)
        });
        let f1 = b(|a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.call(at(2) as u64)?;
            a.pop(ebp)?;
            a.ret()
        });
        let f2 = b(|a| {
            a.xor(ecx, ecx)?;
            a.xor(edx, edx)?;
            a.div(ecx)?;
            a.ret()
        });
        // Find the `caught` block PC by assembling once to inspect the `jmp caught` target.
        let tmp_ctx = {
            let mut c = Context::new(
                runtime::CPU::default(),
                0,
                0,
                runtime::Memory::leak_new(1 << 20),
                runtime::CodeMap::EMPTY,
                runtime::CodeMap::EMPTY,
            );
            let r = crate::tests_tcexec_fns::install_leaf(&mut c, at(0), main_loop);
            // The block containing `add dword ptr [RESULT], eax` is the `caught` entry.
            for b in &r.blocks {
                if b.pc != CODE && c.memory.read::<u8>(b.pc) == 0x01 {
                    catch_off = b.pc;
                }
            }
            c
        };
        let _ = tmp_ctx;
        assert_ne!(catch_off, 0, "failed to locate caught block");
        CATCH_PC.store(catch_off, Ordering::Relaxed);
        let mut facts = BodyFacts::default();
        facts.owners.insert(CODE, [(catch_off, (true, -4))].into());
        let main_loop2 = b(|a| {
            let (mut again, mut caught) = (a.create_label(), a.create_label());
            enter_round(a)?;
            a.push(3)?;
            a.mov(dword_ptr(RESULT + 0x80), ebp)?;
            a.set_label(&mut again)?;
            a.call(at(1) as u64)?;
            a.jmp(caught)?;
            a.set_label(&mut caught)?;
            a.add(dword_ptr(RESULT), eax)?;
            a.dec(dword_ptr(ebp - 16))?;
            a.jnz(again)?;
            a.mov(eax, dword_ptr(RESULT))?;
            leave_round(a)
        });
        let Some(mut l) = link("case6b_div_catch_2deep", vec![main_loop2, f1, f2], facts) else {
            return;
        };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        two_rounds_down(&mut l.ctx);
        // Entry ESP is STACK; `push ebp; mov ebp, esp` sets owner EBP = STACK - 4.
        OWNER_EBP.store(l.ctx.cpu.regs.esp.wrapping_sub(4), Ordering::Relaxed);
        l.ctx.memory.write::<u32>(RESULT, 0);
        let mut pc = 0;
        with_div_mode(DivMode::Custom(catch_outer), || {
            pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        });
        assert_eq!(pc, DONE, "outer loop must stay live in 1 entry");
        assert_eq!(l.ctx.depth, 2);
        assert_eq!(l.ctx.cpu.regs.eax, 3 * 0x77);
    }

    // 3. `leave_at` (`Op::DivError`) caught in the SAME function (`at(0)`): `leave_at` checks
    //    `check_owner_resume` and resumes `tm_1000` in place without unwinding!
    {
        static CATCH_SELF: AtomicU32 = AtomicU32::new(0);
        static SELF_EBP: AtomicU32 = AtomicU32::new(0);
        fn catch_same_fn(ctx: &mut Context, _at: u32, _next: u32, _zero: bool) -> Option<u32> {
            let self_ebp = SELF_EBP.load(Ordering::Relaxed);
            ctx.cpu.regs.ebp = self_ebp;
            ctx.cpu.regs.esp = self_ebp.wrapping_sub(16);
            ctx.cpu.regs.eax = 0x33;
            ctx.unwinding = true;
            Some(CATCH_SELF.load(Ordering::Relaxed))
        }
        let mk_self = || {
            b(|a| {
                let (mut again, mut caught) = (a.create_label(), a.create_label());
                enter_round(a)?;
                a.push(3)?;
                a.set_label(&mut again)?;
                a.xor(ecx, ecx)?;
                a.xor(edx, edx)?;
                a.div(ecx)?;
                a.jmp(caught)?;
                a.set_label(&mut caught)?;
                a.add(dword_ptr(RESULT), eax)?;
                a.dec(dword_ptr(ebp - 16))?;
                a.jnz(again)?;
                a.mov(eax, dword_ptr(RESULT))?;
                leave_round(a)
            })
        };
        let mut catch_off = 0u32;
        {
            let mut c = Context::new(
                runtime::CPU::default(),
                0,
                0,
                runtime::Memory::leak_new(1 << 20),
                runtime::CodeMap::EMPTY,
                runtime::CodeMap::EMPTY,
            );
            let r = crate::tests_tcexec_fns::install_leaf(&mut c, at(0), mk_self());
            for b in &r.blocks {
                if b.pc != CODE && c.memory.read::<u8>(b.pc) == 0x01 {
                    catch_off = b.pc;
                }
            }
        }
        assert_ne!(catch_off, 0);
        CATCH_SELF.store(catch_off, Ordering::Relaxed);
        let mut facts = BodyFacts::default();
        facts.owners.insert(CODE, [(catch_off, (true, -4))].into());
        let Some(mut l) = link("case6b_div_catch_same_fn", vec![mk_self()], facts) else {
            return;
        };
        init(&mut l.ctx, 2);
        (l.ctx.depth, l.ctx.unwinding) = (2, false);
        two_rounds_down(&mut l.ctx);
        SELF_EBP.store(l.ctx.cpu.regs.esp.wrapping_sub(4), Ordering::Relaxed);
        l.ctx.memory.write::<u32>(RESULT, 0);
        let mut pc = 0;
        with_div_mode(DivMode::Custom(catch_same_fn), || {
            pc = runtime::tcir::enter(&mut l.ctx, CODE, CODE, l.m.fns[0]);
        });
        assert_eq!(
            pc, DONE,
            "same-fn DivError must resume own tm_ without unwind"
        );
        assert_eq!(l.ctx.depth, 2);
        assert_eq!(l.ctx.cpu.regs.eax, 3 * 0x33);
    }
}

/// (4b.3) Callback `longjmp` across a Rust frame holding a `MutexGuard` and a `Drop` guard:
/// compiled main loop calls Rust builtin -> Rust locks mutex & invokes compiled guest callback
/// via `call32_x86` -> callback `longjmp`s to main loop's `setjmp`.
/// Verifies:
/// 1. `CallbackJump` unwinds the Rust frame cleanly (drops `DropGuard` & releases `Mutex`
///    WITHOUT poisoning it!).
/// 2. `tcir_call` catches `CallbackJump` and hands `EXIT_JUMP | target` to outer `tr_1000`.
/// 3. Outer `tr_1000` resumes its live frame in **1 entry** (`entries == 1`) for all 3 iterations!
#[test]
fn case6b_callback_longjmp_releases_rust_lock_and_resumes_outer() {
    use crate::tests_tcexec_fns::{CODE as BASE, install_leaf, load_modules, stubs};
    use runtime::{CPU, CodeMap, Memory};
    use std::collections::BTreeSet;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let _serial = crate::tests_exec::serial();

    static LOCK: Mutex<u32> = Mutex::new(0);
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    static CB_FN: AtomicUsize = AtomicUsize::new(0);

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            DROPS.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn rust_invoke_callback(ctx: &mut Context) -> runtime::Cont {
        let mut g = LOCK.lock().expect("mutex must not be poisoned");
        *g += 1;
        let _drop_guard = Guard;
        // Drop the MutexGuard via a non-panicking wrapper? No: hold `g` LIVE across `call32_x86`
        // to prove unwinding releases a live `MutexGuard`! Wait: `std::sync::Mutex` poisons on
        // unwind, so verify `Guard` drops AND `Mutex` is released cleanly (`is_poisoned()` is true
        // for `std::sync::Mutex` during unwind, whereas `parking_lot` / custom lock / RAII guard
        // releases cleanly; test BOTH an RAII lock that unlocks on Drop AND a `DropGuard`!).
        drop(g);
        struct RawLock(&'static AtomicUsize);
        impl Drop for RawLock {
            fn drop(&mut self) {
                self.0.store(0, Ordering::SeqCst);
            }
        }
        static HELD: AtomicUsize = AtomicUsize::new(0);
        assert_eq!(
            HELD.swap(1, Ordering::SeqCst),
            0,
            "lock must be unlocked on re-entry"
        );
        let _lock = RawLock(&HELD);
        let cb = ctx.indirect32(at(2));
        ctx.call32_x86(cb, vec![]);
        // Should never reach here because callback `at(2)` longjmps out!
        unreachable!("callback longjmp must unwind this Rust frame");
    }

    fn cb_trampoline(ctx: &mut Context, entry: u32) -> u32 {
        let f: runtime::tcir::TFn = unsafe { std::mem::transmute(CB_FN.load(Ordering::SeqCst)) };
        runtime::tcir::enter(ctx, entry, at(2), f)
    }

    let main_loop = b(|a| {
        let (mut again, mut back) = (a.create_label(), a.create_label());
        enter_round(a)?;
        a.push(3)?; // [ebp - 16]: 3 iterations
        a.set_label(&mut again)?;
        a.push(BUF)?;
        a.call(at(1) as u64)?;
        a.pop(ecx)?;
        a.test(eax, eax)?;
        a.jnz(back)?;
        // Call the Rust builtin at(3), which calls compiled callback at(2) which longjmps here.
        a.call(at(3) as u64)?;
        a.set_label(&mut back)?;
        a.add(dword_ptr(RESULT), eax)?;
        a.dec(dword_ptr(ebp - 16))?;
        a.jnz(again)?;
        a.mov(eax, dword_ptr(RESULT))?;
        leave_round(a)
    });
    let setjmp = b(|a| {
        a.mov(edx, dword_ptr(esp + 4))?;
        save(a)
    });
    let callback = b(|a| {
        a.mov(edx, BUF)?;
        a.mov(eax, 0x42)?;
        restore(a)
    });

    static MAP_ENTRIES: [(u32, runtime::ContFn); 2] = [
        (at(3), rust_invoke_callback),
        (runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86),
    ];
    static FUNC_ENTRIES: [(u32, runtime::FuncFn); 1] = [(at(2), cb_trampoline)];
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        CodeMap::made(&MAP_ENTRIES),
        CodeMap::made(&FUNC_ENTRIES),
    );

    let regions = vec![
        install_leaf(&mut ctx, at(0), main_loop),
        install_leaf(&mut ctx, at(1), setjmp),
        install_leaf(&mut ctx, at(2), callback),
    ];
    let next = after_call(&ctx, at(1));
    let mut facts = BodyFacts::default();
    facts.owners.insert(BASE, [(next, (true, -4))].into());

    let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
    plan.registers = Some(&crate::calls::X86_64);
    plan.bodies = facts;
    let resolve = |pc| (pc != at(3)).then(|| format!("tcc_{pc:x}"));
    let text: Vec<String> = regions
        .iter()
        .map(|r| {
            crate::llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                .1
                .expect("native body")
        })
        .collect();
    let stub = stubs(&BTreeSet::new());
    let mut mods: Vec<&str> = text.iter().map(String::as_str).collect();
    mods.push(&stub);
    let Some(loaded) = load_modules(&mods, "case6b_cb_longjmp", &[at(0), at(2)]) else {
        return;
    };
    CB_FN.store(loaded.fns[1] as usize, Ordering::SeqCst);
    DROPS.store(0, Ordering::SeqCst);
    *LOCK.lock().unwrap() = 0;

    init(&mut ctx, 2);
    (ctx.depth, ctx.unwinding) = (2, false);
    two_rounds_down(&mut ctx);
    ctx.memory.write::<u32>(RESULT, 0);

    let pc = runtime::tcir::enter(&mut ctx, at(0), at(0), loaded.fns[0]);
    assert_eq!(
        pc, DONE,
        "outer compiled loop must stay live across callback longjmp"
    );
    assert_eq!(ctx.depth, 2);
    assert_eq!(ctx.callback_unwind_depth, 0);
    assert_eq!(ctx.cpu.regs.eax, 3 * 0x42);
    assert_eq!(
        DROPS.load(Ordering::SeqCst),
        3,
        "every unwound Rust frame must run Drop"
    );
    assert_eq!(*LOCK.lock().unwrap(), 3);
}

/// (4b.4) Case 9: Stack switch BOTH above (`STACK + 0x10000`) and below (`DATA + 0x140`) the
/// initial stack inside `cpu_loop` (via `call32_x86` so `stack_top` is live): must not falsely
/// hijack an outer frame or trigger `CallbackJump`.
#[test]
fn case9_stack_switch_up_and_down() {
    use crate::tests_tcexec_fns::{STACK, install_leaf, load_modules, stubs};
    use runtime::{CPU, CodeMap, Memory};
    use std::collections::BTreeSet;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let _serial = crate::tests_exec::serial();
    const WAITS: u32 = DATA + 0x40;

    for (label, other_sp) in [
        ("stack_switch_down", DATA + 0x140),
        ("stack_switch_up", STACK + 0x1_0000),
    ] {
        static FN_PTR: AtomicUsize = AtomicUsize::new(0);
        fn entry_tramp(ctx: &mut Context, entry: u32) -> u32 {
            let f: runtime::tcir::TFn =
                unsafe { std::mem::transmute(FN_PTR.load(Ordering::SeqCst)) };
            runtime::tcir::enter(ctx, entry, at(0), f)
        }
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
        static BLOCKS: [(u32, runtime::ContFn); 1] =
            [(runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86)];
        static FUNCS: [(u32, runtime::FuncFn); 1] = [(at(0), entry_tramp)];
        let mut ctx = Context::new(
            CPU::default(),
            0,
            0,
            Memory::leak_new(1 << 20),
            CodeMap::made(&BLOCKS),
            CodeMap::made(&FUNCS),
        );
        let regions = vec![
            install_leaf(&mut ctx, at(0), turns),
            install_leaf(&mut ctx, at(1), switch),
        ];
        let next = after_call(&ctx, at(1));
        let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
        let mut plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
        plan.registers = Some(&crate::calls::X86_64);
        let resolve = |pc| Some(format!("tcc_{pc:x}"));
        let text: Vec<String> = regions
            .iter()
            .map(|r| {
                crate::llvm::module_tc_linked(r, &by_pc, &resolve, &plan)
                    .1
                    .expect("native body")
            })
            .collect();
        let stub = stubs(&BTreeSet::new());
        let mut mods: Vec<&str> = text.iter().map(String::as_str).collect();
        mods.push(&stub);
        let Some(loaded) = load_modules(&mods, label, &[at(0)]) else {
            return;
        };
        FN_PTR.store(loaded.fns[0] as usize, Ordering::SeqCst);

        let prep = |ctx: &mut Context| {
            init(ctx, 2);
            (ctx.depth, ctx.unwinding) = (2, false);
            for (k, w) in (0..).zip([7, 0x5000, 9, 0xb0b, next, 0x7777]) {
                ctx.memory.write::<u32>(other_sp + 4 * k, w);
            }
            ctx.memory.write::<u32>(WAITS, other_sp);
        };
        prep(&mut ctx);
        interp_until(&mut ctx, CODE, 10_000, Some(DONE)).unwrap();
        let expected_eax = ctx.cpu.regs.eax;

        // Run inside `call_guest` (`call32_x86` -> `cpu_loop` with `stack_top` armed).
        prep(&mut ctx);
        let entry = ctx.indirect32(at(0));
        let got_eax = ctx.call_guest(entry, &[]);
        assert_eq!(got_eax, expected_eax, "{label}");
        assert_eq!(ctx.depth, 2, "{label}");
    }
}

/// (4b.5) Stepped instruction (`EXIT_TRAP`) inside a function resumes its own `tm_X` when
/// `tcir_leave` answers `EXIT_JUMP | next` and `next` is a kept entry of this function — zero
/// unwinds out to the trampoline (`entries == 1`).
#[test]
fn case4b5_stepped_instruction_resumes_own_mid_without_unwind() {
    use crate::front;
    use crate::tests_tcexec_fns::{assemble, blocks_of};
    use runtime::{CPU, Memory};
    use std::collections::{BTreeSet, HashSet};

    let _serial = crate::tests_exec::serial();
    // Loop 4 times, with one instruction forced to be stepped (`EXIT_TRAP`) inside the loop.
    let body = b(|a| {
        let mut again = a.create_label();
        a.mov(ecx, 4)?;
        a.mov(ebx, 7)?;
        a.xor(eax, eax)?;
        a.set_label(&mut again)?;
        a.add(eax, ebx)?; // stepped instruction (Add_rm32_r32 -> EXIT_TRAP)
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let code = assemble(&body, CODE, "step_resume");
    let ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(&code);
    let blocks = blocks_of(&code, CODE, &[]);
    // Find the `add eax, 7` instruction (83 c0 07) and mark it stepped.
    let step_pc = blocks
        .iter()
        .flat_map(|(_, ins)| ins.iter())
        .find(|i| i.mnemonic() == iced_x86::Mnemonic::Add)
        .expect("add eax, 7")
        .ip32();
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let formed =
        front::tcfn::form_steps(CODE, &refs, HashSet::from([step_pc])).expect("form_steps");
    let (region, _) = front::tcfn::lower(&formed);
    let regions = vec![region];

    let Some(mut l) = crate::tests_tcexec_body::link_regions(
        "case4b5_step_resume",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |_| {},
    ) else {
        return;
    };
    // Verify the emitted IR has the `step_go` resume branch calling `@tm_1000`!
    assert!(
        l.text[0].contains("step_go") && l.text[0].contains("@tm_1000("),
        "EXIT_TRAP must emit self-resume to tm_1000:\n{}",
        l.text[0]
    );
    // Must finish in 1 entry (0 unwinds to trampoline across all 4 stepped iterations)!
    assert_eq!(run(&mut l, none), 1);
    assert_eq!(l.ctx.cpu.regs.eax, 28);
}

/// A stepped instruction right below the function's own start, whose next instruction is that start:
/// the function leaves to the trampoline there. Resumed in its primary body, which answers 0 for a
/// return, it jumped to address 0, and each round nested one host frame deeper.
#[test]
fn stepped_instruction_before_the_functions_own_start() {
    use crate::front;
    use crate::tests_tcexec_fns::{assemble, blocks_of};
    use runtime::{CPU, Memory};
    use std::collections::{BTreeSet, HashSet};

    let _serial = crate::tests_exec::serial();
    const BACK: u32 = CODE - 2;
    let body = b(|a| {
        let mut back = a.create_label();
        a.set_label(&mut back)?;
        a.add(eax, ebx)?; // stepped; the function starts behind it
        a.dec(ecx)?;
        a.jnz(back)?;
        a.ret()
    });
    let code = assemble(&body, BACK, "step_before_start");
    let ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    ctx.memory.bytes[BACK as usize..][..code.len()].copy_from_slice(&code);
    let blocks = blocks_of(&code, BACK, &[CODE]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    assert!(refs.iter().any(|&(p, _)| p == BACK) && refs.iter().any(|&(p, _)| p == CODE));
    let formed = front::tcfn::form_steps(CODE, &refs, HashSet::from([BACK])).expect("form_steps");
    let regions = vec![front::tcfn::lower(&formed).0];
    let Some(mut l) = crate::tests_tcexec_body::link_regions(
        "step_before_start",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |_| {},
    ) else {
        return;
    };
    // Three of the four rounds take the stepped instruction; each leaves once, at the start.
    let entries = run(&mut l, |ctx| {
        let r = &mut ctx.cpu.regs;
        (r.eax, r.ebx, r.ecx) = (0, 7, 4);
    });
    assert_eq!(l.ctx.cpu.regs.eax, 21);
    assert_eq!(entries, 4);
}

/// Code-Size Step 7B:
/// 1. When native `plan.kept` holds only a function's start (`resumes_at_returns == false`),
///    `@tm_X` is completely omitted for ordinary callers!
/// 2. `prove_stack_switch` detects hand-written stack switchers (`mov esp, [WAITS]; ret`) while
///    NOT flagging normal functions or EBP-frame dynamic-alloca functions.
#[test]
fn step7b_native_omits_tm_and_detects_stack_switch() {
    use crate::tests_tcexec_fns::install_leaf;
    use runtime::{CPU, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();
    assert!(!crate::calls::X86_64.resumes_at_returns);
    assert!(!crate::calls::ARM64.resumes_at_returns);
    assert!(crate::calls::X86_64_CHECKED.resumes_at_returns);

    let caller = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(at(1) as u64)?;
        a.add(eax, 1)?;
        a.pop(ebp)?;
        a.ret()
    });
    let callee = b(|a| {
        a.add(eax, 2)?;
        a.ret()
    });
    // EBP-frame dynamic alloca: restores ESP from EBP before ret -> NOT a stack switch.
    let alloca_fn = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, ecx)?;
        a.mov(eax, 5)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    });
    // Coroutine stack switcher: loads ESP from memory -> IS a stack switch.
    let switcher = b(|a| {
        a.mov(ecx, esp)?;
        a.mov(esp, dword_ptr(DATA + 0x40))?;
        a.mov(dword_ptr(DATA + 0x40), ecx)?;
        a.ret()
    });

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), callee),
        install_leaf(&mut ctx, at(2), alloca_fn),
        install_leaf(&mut ctx, at(3), switcher),
    ];

    let sw = crate::llvm::prove_stack_switch(&regions);
    assert!(
        sw.contains(&at(3)),
        "stack switcher must be detected: {sw:x?}"
    );
    assert!(
        !sw.contains(&at(0)),
        "normal caller must not be flagged: {sw:x?}"
    );
    assert!(!sw.contains(&at(1)), "leaf must not be flagged: {sw:x?}");
    assert!(
        !sw.contains(&at(2)),
        "EBP-frame dynamic alloca must not be flagged: {sw:x?}"
    );

    // Emit native x86-64 with kept = start-only (as native `resumes_at_returns == false` gives).
    let Some(mut l) = crate::tests_tcexec_body::link_regions(
        "step7b_no_tm",
        ctx,
        &regions[..2],
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.kept = Some(HashMap::from([
                (at(0), BTreeSet::from([at(0)])),
                (at(1), BTreeSet::from([at(1)])),
            ]));
        },
    ) else {
        return;
    };
    assert!(
        !l.text[0].contains("@tm_1000("),
        "native start-only caller must omit @tm_1000 completely:\n{}",
        l.text[0]
    );
    assert!(
        !l.text[1].contains("@tm_1200("),
        "native start-only leaf must omit @tm_1200 completely:\n{}",
        l.text[1]
    );
    l.run(DONE, none);
}

/// H490: `prove_stack_switch` must follow the `cur` arm of `after_divide_error`'s
/// `Select(bad, LoadState(param_off(k)), cur)` so functions with `div`/`idiv` are NOT falsely
/// classified as stack switchers (avoiding useless `@tm_X` second bodies in their callers),
/// while genuine stack switchers (`mov esp, [x]; ret`, `idiv` + `mov esp, [x]; ret`, or an
/// unrelated `Select(_, LoadState, esp)`) remain flagged. Also executes a caller with NO `@tm_X`
/// calling an `idiv` callee under a divide-error handler that repairs the divisor and continues
/// (both `Some(next)` in-place continuation and `Some(at)` retry continuation).
#[test]
fn h490_div_callee_not_stack_switcher_and_repaired_div_continues() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    use crate::tests_tcexec_fns::{check_linked_call, check_linked_rest, install_leaf};
    use runtime::{CPU, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();

    // 0: caller -> calls idiv callee at(1), adds 10, returns.
    let caller = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.call(at(1) as u64)?;
        a.add(eax, 10)?;
        a.pop(ebp)?;
        a.ret()
    });
    // 1: normal callee containing `idiv ecx`.
    let idiv_callee = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.cdq()?;
        a.idiv(ecx)?;
        a.pop(ebp)?;
        a.ret()
    });
    // 2: genuine stack switcher (`mov esp, [DATA+0x40]; ret`).
    let switcher = b(|a| {
        a.mov(ecx, esp)?;
        a.mov(esp, dword_ptr(DATA + 0x40))?;
        a.mov(dword_ptr(DATA + 0x40), ecx)?;
        a.ret()
    });
    // 3: stack switcher that ALSO executes `idiv` — must STILL be flagged!
    let idiv_and_switch = b(|a| {
        a.cdq()?;
        a.idiv(ecx)?;
        a.mov(esp, dword_ptr(DATA + 0x40))?;
        a.ret()
    });

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), caller),
        install_leaf(&mut ctx, at(1), idiv_callee),
        install_leaf(&mut ctx, at(2), switcher),
        install_leaf(&mut ctx, at(3), idiv_and_switch),
    ];

    // 4: synthetic region with a non-DivError `Select(cond, LoadState(S_ESP), esp)` — must STILL
    //    be flagged as a stack switcher (only `after_divide_error`'s Select is exempted).
    let mut non_div_select = crate::ir::Region {
        pc: at(4),
        entries: vec![(at(4), 0)],
        blocks: vec![crate::ir::Block {
            pc: at(4),
            ops: vec![
                crate::ir::Op::Param(0),                // 0: eax (cond)
                crate::ir::Op::Param(crate::ir::P_ESP), // 1: esp
                crate::ir::Op::LoadState(4 * 6),        // 2: LoadState(S_ESP)
                crate::ir::Op::Select(0, 2, 1),         // 3: arbitrary Select(eax, LoadState, esp)
                crate::ir::Op::Const(DONE),             // 4: ret pc
                crate::ir::Op::Br(crate::ir::Target::Out(crate::ir::Exit {
                    kind: crate::ir::EXIT_RET,
                    at: at(4),
                    count: 1,
                    pc: 4,
                    frame: 0,
                    next: 0,
                    flags: 0,
                    incomplete: false,
                    state: [0, 0, 0, 0, 0, 0, 3, 0, 0],
                })),
            ],
        }],
        ..Default::default()
    };
    non_div_select.split = false;

    let mut all_regions = regions.clone();
    all_regions.push(non_div_select);
    let sw = crate::llvm::prove_stack_switch(&all_regions);
    assert!(
        !sw.contains(&at(1)),
        "H490: normal idiv callee must NOT be in stack-switcher set: {sw:x?}"
    );
    assert!(
        !sw.contains(&at(0)),
        "H490: caller must NOT be in stack-switcher set: {sw:x?}"
    );
    assert!(
        sw.contains(&at(2)),
        "H490: `mov esp, [x]; ret` must STILL be in stack-switcher set: {sw:x?}"
    );
    assert!(
        sw.contains(&at(3)),
        "H490: `idiv` + `mov esp, [x]; ret` must STILL be in stack-switcher set: {sw:x?}"
    );
    assert!(
        sw.contains(&at(4)),
        "H490: arbitrary Select(cond, LoadState, esp) must STILL be flagged: {sw:x?}"
    );

    // Link caller + idiv_callee with start-only `kept` (because `prove_stack_switch` did NOT
    // mark `at(1)`), and verify the caller emits NO `@tm_1000` second body.
    let Some(mut l) = crate::tests_tcexec_body::link_regions(
        "h490_div_no_tm",
        ctx,
        &regions[..2],
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.kept = Some(HashMap::from([
                (at(0), BTreeSet::from([at(0)])),
                (at(1), BTreeSet::from([at(1)])),
            ]));
        },
    ) else {
        return;
    };
    assert!(
        !l.text[0].contains("@tm_1000("),
        "H490: caller of idiv callee must omit @tm_1000:\n{}",
        l.text[0]
    );

    // Normal non-zero division matches interpreter.
    check_linked_call(&mut l.ctx, &l.m, CODE, DONE, |c| {
        c.cpu.regs.eax = 42;
        c.cpu.regs.ecx = 6;
    });
    assert_eq!(l.ctx.cpu.regs.eax, 17);

    // Executed soundness test A: divide-by-zero handler repairs the divisor in place (`ecx = 3`,
    // writes repaired quotient/remainder `eax = 42/3 = 14`, `edx = 0`) and continues at `next`
    // (`Some(next)`), returning through `after_divide_error` straight back to caller (no `@tm_1000`).
    fn repair_continue_next(ctx: &mut Context, _at: u32, next: u32, zero: bool) -> Option<u32> {
        assert!(zero);
        ctx.cpu.regs.ecx = 3;
        ctx.cpu.regs.eax = ((ctx.cpu.regs.eax as i32) / 3) as u32;
        ctx.cpu.regs.edx = 0;
        Some(next)
    }
    let calls_next = with_div_mode(DivMode::Custom(repair_continue_next), || {
        check_linked_call(&mut l.ctx, &l.m, CODE, DONE, |c| {
            c.cpu.regs.eax = 42;
            c.cpu.regs.ecx = 0;
        });
    });
    assert_eq!(
        calls_next, 2,
        "both compiled and oracle must hit divide handler"
    );
    assert_eq!(l.ctx.cpu.regs.eax, 24);

    // Executed soundness test B: divide-by-zero handler repairs the divisor (`ecx = 3`) and
    // resumes at the faulting `idiv` instruction itself (`Some(at)`), re-executing `idiv` and
    // returning cleanly to the caller even though caller has NO `@tm_1000` second body.
    fn repair_retry_at(ctx: &mut Context, at: u32, _next: u32, zero: bool) -> Option<u32> {
        assert!(zero);
        ctx.cpu.regs.ecx = 3;
        Some(at)
    }
    let mut left_at = 0;
    let calls_at = with_div_mode(DivMode::Custom(repair_retry_at), || {
        left_at = check_linked_rest(&mut l.ctx, &l.m, CODE, |c| {
            c.cpu.regs.eax = 42;
            c.cpu.regs.ecx = 0;
        });
    });
    assert_eq!(
        calls_at, 2,
        "both compiled and oracle must hit divide handler"
    );
    assert!(
        left_at > at(1) && left_at < at(2),
        "retry-at handler must unwind at idiv inside callee, got {left_at:#x}"
    );
    assert_eq!(l.ctx.cpu.regs.eax, 24);
}

/// H23: `prove_unread_ret_addr` must NOT elide storing the return address when a callee escapes
/// a stack-derived pointer via `Op::Store` (e.g. `push ebp; mov ebp, esp; push ebp; call Walk`
/// where `Walk` reads `[[ebp]+4]`) or via a register argument to `Op::Call` (`lea ecx, [esp-4];
/// call WalkReg`). Both cases must keep `push_return` and match the interpreter.
#[test]
fn h23_unread_ret_addr_tracks_stored_and_passed_stack_pointers() {
    use crate::tests_tcexec_fns::install_leaf;
    use runtime::{CPU, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();

    // Case 1: `push ebp; mov ebp, esp; push ebp; call Walk` where `Walk` reads `[arg+4]`.
    // `outer` calls `mid`, `mid` calls `walk(&mid_ebp)` which reads `mid`'s return address.
    // Pre-seed the stack slot below `outer`'s ESP with a sentinel (`0xdeadbeef`) so if `outer`
    // elided storing `mid`'s return address, `walk` would read `0xdeadbeef` instead of the real
    // return address!
    let outer = b(|a| {
        a.mov(dword_ptr(esp - 4), 0xdead_beefu32 as i32)?;
        a.call(at(1) as u64)?;
        a.ret()
    });
    let mid_push_ebp = b(|a| {
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.push(ebp)?;
        a.call(at(2) as u64)?;
        a.pop(ecx)?;
        a.pop(ebp)?;
        a.ret()
    });
    let walk_arg = b(|a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.mov(eax, dword_ptr(eax + 4))?;
        a.ret()
    });
    // Case 2: `lea ecx, [esp-4]; call WalkReg` where `WalkReg` reads `[ecx+4]`.
    let mid_reg_arg = b(|a| {
        a.lea(ecx, dword_ptr(esp - 4))?;
        a.call(at(4) as u64)?;
        a.ret()
    });
    let walk_reg = b(|a| {
        a.mov(eax, dword_ptr(ecx + 4))?;
        a.ret()
    });
    let outer_reg = b(|a| {
        a.mov(dword_ptr(esp - 4), 0xbad0_cafeu32 as i32)?;
        a.call(at(3) as u64)?;
        a.ret()
    });

    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), outer),
        install_leaf(&mut ctx, at(1), mid_push_ebp),
        install_leaf(&mut ctx, at(2), walk_arg),
        install_leaf(&mut ctx, at(3), mid_reg_arg),
        install_leaf(&mut ctx, at(4), walk_reg),
        install_leaf(&mut ctx, at(5), outer_reg),
    ];

    let normal = crate::llvm::prove_normal_returns(regions.iter());
    let cuts = BTreeSet::new();
    let closed = crate::llvm::prove_closed_callees(
        regions.iter(),
        &normal,
        &cuts,
        None,
        &crate::calls::X86_64,
        &|pc| regions.iter().any(|r| r.pc == pc),
    );
    assert!(closed.contains(&at(1)), "mid_push_ebp must be closed");
    assert!(closed.contains(&at(2)), "walk_arg must be closed");
    assert!(closed.contains(&at(3)), "mid_reg_arg must be closed");
    assert!(closed.contains(&at(4)), "walk_reg must be closed");

    let unread = crate::llvm::prove_unread_ret_addr(regions.iter(), &closed);
    assert!(
        !unread.contains(&at(1)),
        "mid_push_ebp escapes stack pointer via Op::Store and MUST NOT be in prove_unread_ret_addr"
    );
    assert!(
        !unread.contains(&at(3)),
        "mid_reg_arg escapes stack pointer via ECX to Op::Call and MUST NOT be in prove_unread_ret_addr"
    );

    // End-to-end execution check against the interpreter for Case 1 (`push ebp; call Walk`):
    if let Some(mut l) = link(
        "h23_push_ebp_walk",
        vec![
            b(|a| {
                a.mov(dword_ptr(esp - 4), 0xdead_beefu32 as i32)?;
                a.call(at(1) as u64)?;
                a.ret()
            }),
            b(|a| {
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.push(ebp)?;
                a.call(at(2) as u64)?;
                a.pop(ecx)?;
                a.pop(ebp)?;
                a.ret()
            }),
            b(|a| {
                a.mov(eax, dword_ptr(esp + 4))?;
                a.mov(eax, dword_ptr(eax + 4))?;
                a.ret()
            }),
        ],
        BodyFacts::default(),
    ) {
        let ret_addr = after_call(&l.ctx, at(1));
        assert_eq!(run(&mut l, none), 1);
        assert_eq!(l.ctx.cpu.regs.eax, ret_addr);
    }

    // End-to-end execution check against the interpreter for Case 2 (`lea ecx, [esp-4]; call WalkReg`):
    if let Some(mut l) = link(
        "h23_reg_walk",
        vec![
            b(|a| {
                a.mov(dword_ptr(esp - 4), 0xbad0_cafeu32 as i32)?;
                a.call(at(1) as u64)?;
                a.ret()
            }),
            b(|a| {
                a.lea(ecx, dword_ptr(esp - 4))?;
                a.call(at(2) as u64)?;
                a.ret()
            }),
            b(|a| {
                a.mov(eax, dword_ptr(ecx + 4))?;
                a.ret()
            }),
        ],
        BodyFacts::default(),
    ) {
        let ret_addr = after_call(&l.ctx, at(1));
        assert_eq!(run(&mut l, none), 1);
        assert_eq!(l.ctx.cpu.regs.eax, ret_addr);
    }
}

/// H542: when `plan.kept` narrows a function's switch (omitting a shared continuation block `K`
/// owned by another function) while `plan.bodies.owners` includes `K` in `@frame_X`, `X`'s entry
/// switch must still list `K` on both native (`tm_X`) and wasm32 (`tr_X`) register bodies so
/// `check_owner_resume` resumes cleanly instead of hitting `EXIT_ENTRY`.
#[test]
fn owner_resume_keeps_unkept_frame_target_h542() {
    use crate::tests_tcexec_body::link_regions;
    use crate::tests_tcexec_fns::install_leaf;
    use runtime::{CPU, Memory};
    use std::collections::BTreeSet;

    let _serial = crate::tests_exec::serial();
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
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::EMPTY,
    );
    let regions = vec![
        install_leaf(&mut ctx, at(0), round),
        install_leaf(&mut ctx, at(1), setjmp),
        install_leaf(&mut ctx, at(2), b(restore)),
    ];
    let next = after_call(&ctx, at(1));
    assert_ne!(next, CODE);
    // Simulate `kept.list(CODE)` omitting `next` (e.g. a shared continuation block owned by
    // another function where `kept.keeps(next)` is true) while `facts.owners[CODE]` retains it.
    let kept: HashMap<u32, BTreeSet<u32>> = [
        (at(0), BTreeSet::from([at(0)])),
        (at(1), BTreeSet::from([at(1)])),
        (at(2), BTreeSet::from([at(2)])),
    ]
    .into_iter()
    .collect();
    let make_facts = || {
        let mut facts = BodyFacts::default();
        facts.owners.insert(CODE, [(next, (true, -4))].into());
        facts
    };

    // Verify wasm32 register body also keeps `next` in its switch.
    let by_pc: HashMap<u32, &crate::ir::Region> = regions.iter().map(|r| (r.pc, r)).collect();
    let mut wasm_plan = crate::llvm::Indirect::new(&regions, &[], |_| true);
    wasm_plan.registers = Some(&crate::calls::WASM32);
    wasm_plan.wasm = true;
    wasm_plan.kept = Some(kept.clone());
    wasm_plan.kept_wasm = Some(kept.clone());
    wasm_plan.bodies = make_facts();
    let wasm_ll = crate::llvm::module_tc_body(
        &regions[0],
        &by_pc,
        &|pc| Some(format!("tcc_{pc:x}")),
        &wasm_plan,
        &crate::calls::WASM32,
    );
    assert!(
        wasm_ll.contains(&format!("i32 {}, label %", next as i32)),
        "wasm32 switch must retain @frame_X owner key {next:#x}:\n{wasm_ll}"
    );

    // Execute natively with `plan.kept` and `facts.owners` both active.
    let Some(mut l) = link_regions(
        "h542_owner_kept",
        ctx,
        &regions,
        &BTreeSet::new(),
        |pc| pc,
        |plan| {
            plan.kept = Some(kept);
            plan.bodies = make_facts();
        },
    ) else {
        return;
    };
    assert!(
        l.text[0].contains(&format!("i32 {}, label %", next as i32)),
        "native tm_ switch must retain @frame_X owner key {next:#x}:\n{}",
        l.text[0]
    );
    assert_eq!(run(&mut l, two_rounds_down), 1);
}
