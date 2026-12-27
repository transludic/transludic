//! facts_pops.rs (deusex-web issue 2972): what calls take off the stack, on small functions
//! through tc's front end.

use iced_x86::code_asm::*;

use crate::facts::pops::{OUT_NO_RETURN, Popped, Sum, out_pops};
use crate::facts::{Facts, FuncFacts, Options, SiteKind, analyze};
use crate::ir::Region;
use crate::tests_facts::{Body, STRICT, region};
use crate::tests_tcexec_fns::DATA;

const F: u32 = 0x1000;
const G: u32 = 0x2000;
const H: u32 = 0x3000;
/// An import's slot, and what it holds pops `POPS` bytes; the slot of one that doesn't return.
const SLOT: u32 = DATA + 0x40;
const POPS: u32 = 12;
const EXIT: u32 = DATA + 0x44;

fn of(bodies: &[(u32, Body)]) -> Facts {
    let r: Vec<Region> = bodies.iter().map(|&(pc, b)| region(pc, b)).collect();
    let opt = Options {
        pops: true,
        ..STRICT
    };
    analyze(&r.iter().collect::<Vec<_>>(), opt, &|at| match at {
        SLOT => Some(out_pops(POPS)),
        EXIT => Some(OUT_NO_RETURN),
        _ => None,
    })
}

fn popped(f: &FuncFacts) -> Vec<Popped> {
    let calls = f.sites.iter().filter(|s| s.kind == SiteKind::Call);
    calls.map(|s| s.popped).collect()
}

/// A method of the object at `obj`: `mov ecx, [obj]; mov eax, [ecx]; call [eax + slot]`.
fn method(a: &mut CodeAssembler, obj: u32, slot: u32) -> Result<(), iced_x86::IcedError> {
    a.mov(ecx, dword_ptr(obj))?;
    a.mov(eax, dword_ptr(ecx))?;
    a.call(dword_ptr(eax + slot))
}

use Popped::{Guess, Proved, Unknown};

/// One call behind one unknown: the `ret` places it, whatever was pushed.
#[test]
fn one_call_between_known_places() {
    let f = of(&[
        (F, |a| {
            a.push(1)?;
            a.push(2)?;
            method(a, DATA, 4)?;
            a.ret_1(8)
        }),
        (G, |a| {
            a.push(1)?;
            a.push(2)?;
            method(a, DATA, 8)?;
            a.add(esp, 8)?;
            a.ret()
        }),
    ]);
    assert_eq!(popped(&f.funcs[&F]), [Proved(8)]);
    assert_eq!(f.funcs[&F].returns, Sum::Own(8));
    assert_eq!(popped(&f.funcs[&G]), [Proved(0)]);
    assert!(f.funcs[&F].returns_placed() && f.funcs[&G].returns_placed());
}

/// `a->set(b->get(), x)`: 8 bytes in all, and how they split isn't known. Another call of `get`
/// that stands alone shows it.
const NESTED: Body = |a| {
    a.push(7)?;
    method(a, DATA, 8)?;
    a.push(eax)?;
    method(a, DATA + 4, 12)?;
    a.ret()
};

#[test]
fn a_call_for_an_argument_of_a_call() {
    let f = &of(&[(F, NESTED)]).funcs[&F];
    // The sum fits "each pops its own", which proves nothing.
    assert_eq!(popped(f), [Guess(4), Guess(4)]);
    // Behind both esp is known again.
    assert_eq!((f.returns, f.returns_placed()), (Sum::Own(0), true));
    let get: Body = |a| {
        method(a, DATA, 8)?;
        a.ret()
    };
    let all = of(&[(F, NESTED), (G, get)]);
    assert_eq!(popped(&all.funcs[&G]), [Proved(0)]);
    assert_eq!(popped(&all.funcs[&F]), [Guess(0), Guess(8)]);
}

/// The same with four words waiting, two of them addresses of locals the code reads after.
#[test]
fn locals_behind_a_guess() {
    let f = &of(&[(F, |a| {
        a.sub(esp, 16)?;
        a.lea(eax, dword_ptr(esp + 8))?;
        a.lea(edx, dword_ptr(esp + 4))?;
        a.push(1)?;
        a.push(eax)?;
        a.push(edx)?;
        a.push(2)?;
        method(a, DATA, 8)?;
        a.mov(edx, dword_ptr(DATA + 8))?;
        method(a, DATA + 4, 12)?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(esp, 16)?;
        a.ret()
    })])
    .funcs[&F];
    let [a, b] = popped(f)[..] else { panic!() };
    assert!(matches!((a, b), (Guess(a), Guess(b)) if a + b == 16));
    // Nothing rests on esp between the two calls; behind both it is known.
    let known: Vec<bool> = f.sites.iter().map(|s| s.esp.is_some()).collect();
    assert_eq!(known, [true, false, true][..f.sites.len()]);
}

/// Two cdecl calls share one `add esp`: the sum is 0, so each is.
#[test]
fn one_cleanup_for_two_calls() {
    let f = &of(&[(F, |a| {
        a.sub(esp, 32)?;
        for i in 0..5 {
            a.push(i)?;
        }
        a.call(dword_ptr(DATA))?;
        for i in 0..3 {
            a.push(i)?;
        }
        a.call(dword_ptr(DATA + 4))?;
        a.add(esp, 0x20)?;
        a.mov(eax, dword_ptr(esp + 4))?;
        a.add(esp, 32)?;
        a.ret()
    })])
    .funcs[&F];
    assert_eq!(popped(f), [Proved(0), Proved(0)]);
}

/// A frame pointer hides what a call popped; the saved registers show it, if there are any.
#[test]
fn with_a_frame_pointer() {
    let all = of(&[
        (F, |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(esi)?;
            a.push(1)?;
            a.call(dword_ptr(DATA))?;
            a.pop(esi)?;
            a.mov(esp, ebp)?;
            a.pop(ebp)?;
            a.ret()
        }),
        (G, |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(1)?;
            a.push(2)?;
            a.call(dword_ptr(DATA))?;
            a.leave()?;
            a.ret_1(4)
        }),
        (H, |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.push(1)?;
            a.push(2)?;
            a.call(dword_ptr(DATA + 4))?;
            a.add(esp, 8)?;
            a.leave()?;
            a.ret()
        }),
    ]);
    assert_eq!(popped(&all.funcs[&F]), [Proved(4)]);
    // Nothing places it but the pushes; the method is the one F calls.
    assert_eq!(popped(&all.funcs[&G]), [Guess(4)]);
    assert_eq!(popped(&all.funcs[&H]), [Guess(0)]);
    for (f, n) in [(F, 0), (G, 4), (H, 0)] {
        let f = &all.funcs[&f];
        assert_eq!((f.returns, f.returns_placed()), (Sum::Own(n), true));
    }
}

/// Paths meet: the loop's call takes what the loop pushes.
#[test]
fn around_a_loop() {
    let f = &of(&[(F, |a| {
        let mut l = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.set_label(&mut l)?;
        a.push(ecx)?;
        a.push(edx)?;
        a.call(dword_ptr(DATA))?;
        a.dec(dword_ptr(DATA + 8))?;
        a.jne(l)?;
        a.leave()?;
        a.ret()
    })])
    .funcs[&F];
    assert_eq!(popped(f), [Proved(8)]);
}

/// An import by its signature, also through a register that holds the slot's word.
#[test]
fn imports() {
    let f = &of(&[(F, |a| {
        a.push(esi)?;
        a.mov(esi, dword_ptr(SLOT))?;
        for _ in 0..2 {
            for i in 0..3 {
                a.push(i)?;
            }
            a.call(esi)?;
        }
        a.push(7)?;
        method(a, DATA, 8)?;
        a.push(eax)?;
        a.push(1)?;
        a.push(1)?;
        a.call(dword_ptr(SLOT))?;
        a.pop(esi)?;
        a.ret()
    })])
    .funcs[&F];
    let n = Proved(POPS as i32);
    assert_eq!(popped(f), [n, n, Proved(4), n]);
}

/// What follows a callee that doesn't come back is no path: its pushes prove nothing.
#[test]
fn a_callee_that_does_not_return() {
    let f = &of(&[(F, |a| {
        let mut l = a.create_label();
        a.push(1)?;
        a.call(dword_ptr(DATA))?;
        a.test(eax, eax)?;
        a.je(l)?;
        a.push(3)?;
        a.call(dword_ptr(EXIT))?;
        a.set_label(&mut l)?;
        a.ret()
    })])
    .funcs[&F];
    assert_eq!(popped(f)[0], Proved(4));
    assert!(f.returns_placed());
}

#[test]
fn direct_callees_and_recursion() {
    let all = of(&[
        (F, |a| {
            let mut l = a.create_label();
            a.dec(dword_ptr(esp + 4))?;
            a.je(l)?;
            a.push(dword_ptr(esp + 4))?;
            a.call(F as u64)?;
            a.push(1)?;
            a.call(dword_ptr(DATA))?;
            a.set_label(&mut l)?;
            a.ret_1(4)
        }),
        (G, |a| {
            a.push(2)?;
            a.call(F as u64)?;
            a.jmp(dword_ptr(SLOT))
        }),
    ]);
    assert_eq!(popped(&all.funcs[&F]), [Proved(4), Proved(4)]);
    assert_eq!(all.funcs[&F].returns, Sum::Own(4));
    assert_eq!(popped(&all.funcs[&G]), [Proved(4)]);
}

/// The shapes of the compiler's helpers that hand their caller a frame. This one links a
/// handler, saves ebp where its return address was and sets it.
const EH: Body = |a| {
    a.push(-1)?;
    a.push(eax)?;
    a.mov(eax, dword_ptr(DATA))?;
    a.push(eax)?;
    a.mov(eax, dword_ptr(esp + 12))?;
    a.mov(dword_ptr(DATA), esp)?;
    a.mov(dword_ptr(esp + 12), ebp)?;
    a.lea(ebp, dword_ptr(esp + 12))?;
    a.push(eax)?;
    a.ret()
};

#[test]
fn a_helper_that_moves_its_return_address() {
    let all = of(&[
        (F, |a| {
            a.mov(eax, 0x1234)?;
            a.call(G as u64)?;
            a.sub(esp, 8)?;
            a.push(esi)?;
            a.push(1)?;
            a.call(dword_ptr(DATA + 4))?;
            a.mov(ecx, dword_ptr(ebp - 12))?;
            a.pop(esi)?;
            a.mov(dword_ptr(DATA), ecx)?;
            a.leave()?;
            a.ret()
        }),
        (G, EH),
    ]);
    let (f, g) = (&all.funcs[&F], &all.funcs[&G]);
    assert_eq!(g.returns, Sum::Moved(Some(-16)));
    assert!(!g.returns_placed());
    assert_eq!(popped(f), [Proved(-16), Proved(4)]);
    assert_eq!((f.returns, f.returns_placed()), (Sum::Own(0), true));
}

/// The slot the return address came from says nothing about where the `ret` pops: it may still
/// hold the address (a helper that makes room), or something else by then (one that makes room
/// of an argument's size and stores into the slot, as the compiler's `__SEH_prolog` does).
#[test]
fn a_return_address_pushed_again() {
    let all = of(&[
        (F, |a| {
            a.call(G as u64)?;
            a.push(1)?;
            a.call(dword_ptr(DATA + 4))?;
            a.add(esp, 8)?;
            a.ret()
        }),
        (F + 0x200, |a| {
            a.push(0x18)?;
            a.push(DATA)?;
            a.call(H as u64)?;
            a.push(esi)?;
            a.push(1)?;
            a.call(dword_ptr(DATA + 4))?;
            a.pop(esi)?;
            a.leave()?;
            a.ret()
        }),
        (F + 0x400, |a| {
            a.push(1)?;
            a.push(2)?;
            a.call((G + 0x200) as u64)?;
            a.ret()
        }),
        // Eight bytes of room; the old slot keeps the address.
        (G, |a| {
            a.mov(eax, dword_ptr(esp))?;
            a.sub(esp, 4)?;
            a.push(eax)?;
            a.ret()
        }),
        // Takes its two arguments off by hand.
        (G + 0x200, |a| {
            a.pop(ecx)?;
            a.add(esp, 8)?;
            a.push(ecx)?;
            a.ret()
        }),
        (H, |a| {
            a.push(eax)?;
            a.mov(eax, dword_ptr(esp + 12))?;
            a.mov(dword_ptr(esp + 12), ebp)?;
            a.lea(ebp, dword_ptr(esp + 12))?;
            a.sub(esp, eax)?;
            a.push(ebx)?;
            a.mov(eax, dword_ptr(ebp - 8))?;
            a.push(eax)?;
            a.mov(eax, dword_ptr(ebp - 4))?;
            a.mov(dword_ptr(ebp - 8), eax)?;
            a.ret()
        }),
    ]);
    let f = |pc: u32| &all.funcs[&pc];
    assert_eq!(f(G).returns, Sum::Moved(Some(-8)));
    assert_eq!(f(G + 0x200).returns, Sum::Moved(Some(8)));
    assert_eq!(f(H).returns, Sum::Moved(None));
    assert_eq!(popped(f(F)), [Proved(-8), Proved(4)]);
    // Below the caller's two words: the return address's slot, eax, 24 bytes, ebx.
    assert_eq!(
        popped(f(F + 0x200)),
        [Proved(-(4 + 4 + 0x18 + 4)), Proved(4)]
    );
    assert_eq!(popped(f(F + 0x400)), [Proved(8)]);
    for (pc, n) in [(F, 0), (F + 0x200, 0), (F + 0x400, 0)] {
        assert_eq!((f(pc).returns, f(pc).returns_placed()), (Sum::Own(n), true));
    }
}

/// Room of a size in a register or on the stack: what the caller passes decides.
#[test]
fn a_helper_that_makes_room() {
    // eax bytes, page by page.
    let room: Body = |a| {
        let (mut again, mut last) = (a.create_label(), a.create_label());
        a.push(ecx)?;
        a.lea(ecx, dword_ptr(esp + 8))?;
        a.set_label(&mut again)?;
        a.cmp(eax, 0x1000)?;
        a.jb(last)?;
        a.sub(ecx, 0x1000)?;
        a.sub(eax, 0x1000)?;
        a.test(dword_ptr(ecx), eax)?;
        a.jmp(again)?;
        a.set_label(&mut last)?;
        a.sub(ecx, eax)?;
        a.mov(eax, esp)?;
        a.test(dword_ptr(ecx), eax)?;
        a.mov(esp, ecx)?;
        a.mov(ecx, dword_ptr(eax))?;
        a.mov(eax, dword_ptr(eax + 4))?;
        a.push(eax)?;
        a.ret()
    };
    // The argument's bytes and a frame; the return address is moved below it.
    let frame: Body = |a| {
        a.mov(eax, dword_ptr(esp + 4))?;
        a.mov(dword_ptr(esp + 4), ebp)?;
        a.lea(ebp, dword_ptr(esp + 4))?;
        a.sub(esp, eax)?;
        a.push(ebx)?;
        a.push(esi)?;
        a.push(edi)?;
        a.push(dword_ptr(ebp - 4))?;
        a.ret()
    };
    let unframe: Body = |a| {
        a.pop(ecx)?;
        a.pop(edi)?;
        a.pop(esi)?;
        a.pop(ebx)?;
        a.leave()?;
        a.push(ecx)?;
        a.ret()
    };
    let all = of(&[
        (F, |a| {
            a.mov(eax, 0x2340)?;
            a.call(G as u64)?;
            a.push(1)?;
            a.call(dword_ptr(DATA + 4))?;
            a.add(esp, 0x2340)?;
            a.ret()
        }),
        (F + 0x200, |a| {
            a.push(ebp)?;
            a.mov(ebp, esp)?;
            a.mov(eax, dword_ptr(ebp + 8))?;
            a.call(G as u64)?;
            a.leave()?;
            a.ret()
        }),
        (F + 0x400, |a| {
            a.push(0x18)?;
            a.call(H as u64)?;
            a.push(1)?;
            a.call(dword_ptr(DATA + 4))?;
            a.call((H + 0x200) as u64)?;
            a.ret_1(8)
        }),
        (G, room),
        (H, frame),
        (H + 0x200, unframe),
    ]);
    let f = |pc: u32| &all.funcs[&pc];
    for g in [G, H] {
        assert!(matches!(f(g).returns, Sum::Moved(_)), "{:?}", f(g).returns);
    }
    assert_eq!(popped(f(F)), [Proved(-0x2340), Proved(4)]);
    assert_eq!(popped(f(F + 0x200)), [Unknown]);
    // The argument's word holds ebp. Below it: the return address's old slot, 24 bytes, three
    // registers.
    assert_eq!(popped(f(F + 0x400))[0], Proved(-(4 + 0x18 + 12)));
    for (pc, n) in [(F, 0), (F + 0x200, 0), (F + 0x400, 8)] {
        assert_eq!((f(pc).returns, f(pc).returns_placed()), (Sum::Own(n), true));
    }
}

/// A function that hands on the address of its return address isn't placed.
#[test]
fn the_return_address_escapes() {
    let f = &of(&[(F, |a| {
        a.mov(eax, esp)?;
        a.push(eax)?;
        a.call(dword_ptr(DATA))?;
        a.ret()
    })])
    .funcs[&F];
    assert_eq!((popped(f), f.returns_placed()), (vec![Proved(4)], false));
}

/// H518: a join must NEVER place `esp` behind a conditional dynamic stack move:
/// 1. a `Sum::Moved(None)` callee (`ret`-based `_alloca`/`_chkstk`),
/// 2. a `Sum::Unknown` callee with a computed exit (`jmp eax`-based `_chkstk` or `mov eax,[esp]; jmp eax`),
/// 3. an inline `Key::Moved` (`sub esp, eax`), including when followed by an ordinary pointer call
///    before the join.
/// Ordinary unknown pointer callees and aligned `and esp, -16` frames must keep their joins.
#[test]
fn conditional_stack_movers_are_not_placed_by_join() {
    // Form 1 callee: `ret`-based `_chkstk` (`Sum::Moved(None)`).
    let alloca_ret: Body = |a| {
        a.pop(ecx)?;
        a.sub(esp, eax)?;
        a.push(ecx)?;
        a.ret()
    };
    // Form 2a callee: `jmp eax`-based Storm `_chkstk` (`Sum::Unknown` with computed exit).
    let alloca_jmp: Body = |a| {
        a.push(ecx)?;
        a.lea(ecx, dword_ptr(esp + 8))?;
        a.sub(ecx, eax)?;
        a.mov(eax, esp)?;
        a.mov(esp, ecx)?;
        a.mov(ecx, dword_ptr(eax))?;
        a.mov(eax, dword_ptr(eax + 4))?;
        a.jmp(eax)
    };
    // Form 2b callee: Storm `150064e7` (`mov eax, [esp]; jmp eax` leaves ret addr on stack).
    let stays_jmp: Body = |a| {
        a.add(ecx, 5)?;
        a.mov(eax, dword_ptr(esp))?;
        a.jmp(eax)
    };
    // Form 2c callee: direct tail-jump wrapper to Form 2a.
    const H2: u32 = 0x3200;
    const H3: u32 = 0x3400;
    const H4: u32 = 0x3600;
    let wrap_jmp: Body = |a| a.jmp(H2 as u64);

    let f_form1: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(H as u64)?;
        a.mov(eax, esp)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.mov(dword_ptr(eax + 12), 5)?;
        a.set_label(&mut j)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(edx, dword_ptr(ecx + 12))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let f_form2a: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(H2 as u64)?;
        a.mov(eax, esp)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.mov(dword_ptr(eax + 12), 5)?;
        a.set_label(&mut j)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(edx, dword_ptr(ecx + 12))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let f_form2b: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(H3 as u64)?;
        a.mov(eax, esp)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.mov(dword_ptr(eax + 12), 5)?;
        a.set_label(&mut j)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(edx, dword_ptr(ecx + 12))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    let f_form2c: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(H4 as u64)?;
        a.mov(eax, esp)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.mov(dword_ptr(eax + 12), 5)?;
        a.set_label(&mut j)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(edx, dword_ptr(ecx + 12))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    // Form 3: conditional `sub esp, eax` (`Key::Moved`) followed by an ordinary pointer call
    // before the join; neither the `sub esp, eax` nor the pointer call after it may be placed.
    let f_form3: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.sub(esp, eax)?;
        a.call(dword_ptr(DATA))?;
        a.mov(eax, esp)?;
        a.mov(dword_ptr(ebp - 4), eax)?;
        a.mov(dword_ptr(eax + 12), 5)?;
        a.set_label(&mut j)?;
        a.mov(ecx, dword_ptr(ebp - 4))?;
        a.mov(edx, dword_ptr(ecx + 12))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    // Positive retention: conditional ordinary pointer call MUST keep its join (`Proved(0)`)
    // and frame hiding.
    let f_ptr_ok: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.sub(esp, 4)?;
        a.mov(dword_ptr(ebp - 4), ecx)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.call(dword_ptr(DATA))?;
        a.set_label(&mut j)?;
        a.mov(eax, dword_ptr(ebp - 4))?;
        a.add(eax, dword_ptr(ebp + 8))?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };
    // Positive retention: `and esp, -16` aligned frame with a conditional pointer call inside it
    // keeps its join (`Proved(0)`) relative to the aligned base without placing it at `entry_esp`.
    let f_aligned_ok: Body = |a| {
        let mut j = a.create_label();
        a.push(ebp)?;
        a.mov(ebp, esp)?;
        a.and(esp, -16)?;
        a.sub(esp, 16)?;
        a.test(eax, eax)?;
        a.je(j)?;
        a.push(ecx)?;
        a.call(dword_ptr(DATA))?;
        a.add(esp, 4)?;
        a.set_label(&mut j)?;
        a.mov(esp, ebp)?;
        a.pop(ebp)?;
        a.ret()
    };

    const F1: u32 = 0x1000;
    const F2A: u32 = 0x1200;
    const F2B: u32 = 0x1400;
    const F2C: u32 = 0x1600;
    const F3: u32 = 0x1800;
    const FPTR: u32 = 0x1a00;
    const FALIGN: u32 = 0x1c00;

    let regions: Vec<Region> = [
        (F1, f_form1),
        (F2A, f_form2a),
        (F2B, f_form2b),
        (F2C, f_form2c),
        (F3, f_form3),
        (FPTR, f_ptr_ok),
        (FALIGN, f_aligned_ok),
        (H, alloca_ret),
        (H2, alloca_jmp),
        (H3, stays_jmp),
        (H4, wrap_jmp),
    ]
    .iter()
    .map(|&(pc, b)| region(pc, b))
    .collect();
    let opt = Options {
        pops: true,
        ..STRICT
    };
    let all = crate::facts::analyze(&regions.iter().collect::<Vec<_>>(), opt, &|_| None);
    let join_pc = |pc: u32| {
        let r = regions.iter().find(|r| r.pc == pc).unwrap();
        // Join block is the last block (both `je J` and fallthrough target it).
        r.blocks.last().unwrap().pc
    };
    assert_eq!(all.funcs[&H].returns, Sum::Moved(None));
    assert_eq!(all.funcs[&H2].returns, Sum::Unknown);
    assert_eq!(all.funcs[&H3].returns, Sum::Unknown);
    assert_eq!(all.funcs[&H4].returns, Sum::Unknown);

    let frames = all.frames(
        opt,
        &crate::facts::frame::Around {
            open: &|_| false,
            unseen: &|_| false,
            skip: &|_| false,
        },
    );

    for (name, pc, expect_unknown) in [
        ("Form 1 (Sum::Moved(None))", F1, true),
        ("Form 2a (Sum::Unknown jmp eax)", F2A, true),
        ("Form 2b (Sum::Unknown stays jmp)", F2B, true),
        ("Form 2c (Sum::Unknown tail wrap)", F2C, true),
        ("Form 3 (Key::Moved + ptr call)", F3, false),
    ] {
        let f = &all.funcs[&pc];
        assert_eq!(
            (f.returns, f.returns_placed()),
            (Sum::Own(0), true),
            "{name}: caller itself still returns normally via mov esp, ebp"
        );
        if expect_unknown {
            assert_eq!(
                popped(f),
                [Unknown],
                "{name}: dynamic-move callee must NOT be proved or guessed by join"
            );
        } else {
            assert!(
                !matches!(popped(f).as_slice(), [Proved(_)]),
                "{name}: pointer call behind Key::Moved must NOT be proved by join: {:?}",
                popped(f)
            );
            assert!(
                f.sites
                    .iter()
                    .filter(|s| s.kind == SiteKind::Call)
                    .all(|s| s.esp.is_none()),
                "{name}: call behind Key::Moved must NOT have placed entry esp"
            );
        }
        // `esp` at the join block MUST NOT be placed, and arguments must NOT be hidden.
        let jp = join_pc(pc);
        assert!(
            frames.get(&pc).is_none_or(|fr| fr.esp(jp).is_none()),
            "{name}: join block esp must NOT be placed"
        );
        assert!(
            frames
                .get(&pc)
                .is_none_or(|fr| !fr.hides(crate::facts::frame::Touch::Slot(4, 4))),
            "{name}: caller with dynamic stack store must NOT hide arg slot"
        );
    }

    // Positive retention checks: ordinary conditional pointer call keeps its join & frame slots.
    assert_eq!(popped(&all.funcs[&FPTR]), [Proved(0)]);
    let fr_ptr = frames
        .get(&FPTR)
        .expect("ordinary conditional pointer call must keep its frame");
    assert!(
        fr_ptr.esp(join_pc(FPTR)).is_some(),
        "ordinary conditional pointer call must keep join esp placed"
    );
    assert!(
        fr_ptr.hides_locals() && fr_ptr.hides(crate::facts::frame::Touch::Slot(4, 4)),
        "ordinary conditional pointer call must keep hidden local and arg slots"
    );
    assert_eq!(popped(&all.funcs[&FALIGN]), [Proved(0)]);
}
