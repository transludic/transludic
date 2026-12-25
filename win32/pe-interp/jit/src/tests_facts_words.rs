//! facts_words.rs (deusex-web issue 3097): what the calls and ways out of small functions hand
//! over, through tc's front end.

use iced_x86::code_asm::*;

use crate::facts::lanes::Lanes;
use crate::facts::words::{ALL, Hand};
use crate::tests_facts::{Body, ips, region};
use crate::tests_facts_lanes::{chunk, of, with, x};
use crate::tests_tcexec_fns::DATA;

const F: u32 = 0x1000;
const G: u32 = 0x2000;

/// G with two results, xmm0 always and xmm3 on one path, taking xmm1: the convention of
/// link-time code generation.
const G_FLOATS: Body = |a| {
    let mut l = a.create_label();
    a.movss(xmm0, xmm1)?;
    a.test(eax, eax)?;
    a.je(l)?;
    a.movss(xmm3, dword_ptr(DATA))?;
    a.set_label(&mut l)?;
    a.ret()
};

fn hand(before: Lanes, rest: Lanes, changed: Lanes) -> Hand {
    Hand {
        before,
        rest,
        changed,
    }
}

/// The callee gets what it reads (xmm1) and what it changes on one path only (xmm3); what it
/// leaves alone (xmm2) is needed where the call doesn't come back, and what nobody reads
/// (xmm4, and xmm0 before the call) nowhere.
#[test]
fn a_call_hands_over_what_is_read() {
    let body: Body = |a| {
        for (r, k) in [(xmm0, 0), (xmm1, 4), (xmm2, 8), (xmm3, 12), (xmm4, 16)] {
            a.movss(r, dword_ptr(DATA + k))?;
        }
        a.call(G as u64)?;
        a.addss(xmm0, xmm2)?;
        a.addss(xmm0, xmm3)?;
        a.movss(dword_ptr(DATA), xmm0)?;
        a.ret()
    };
    let all = of(&[(F, body), (G, G_FLOATS)]);
    let (at, w) = (ips(F, body), &all[&F].words);
    assert_eq!(
        w.call(at[5]),
        hand(x(1, 1) | x(3, 1), x(2, 1), x(0, 1) | x(3, 15))
    );
    // F returns nothing, G xmm0 and xmm3.
    assert_eq!(w.out(at[9], None), 0);
    let ret = *ips(G, G_FLOATS).last().unwrap();
    assert_eq!(all[&G].words.out(ret, None), x(0, 1) | x(3, 1));
}

/// Two functions that use the same registers, each for itself, hand over nothing.
#[test]
fn a_call_between_users_of_the_same_registers() {
    let body: Body = |a| {
        a.movaps(xmm0, xmmword_ptr(DATA))?;
        a.movaps(xmmword_ptr(DATA + 16), xmm0)?;
        a.call(G as u64)?;
        a.movaps(xmm0, xmmword_ptr(DATA))?;
        a.movaps(xmmword_ptr(DATA + 16), xmm0)?;
        a.ret()
    };
    let all = of(&[(F, body), (G, body)]);
    let w = &all[&F].words;
    assert_eq!(w.call(ips(F, body)[2]), hand(0, 0, x(0, 15)));
}

/// Behind a pointer everything goes both ways, whatever is read after the call: an argument in
/// a register shows nowhere else.
#[test]
fn a_call_through_a_pointer() {
    let body: Body = |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.call(dword_ptr(DATA + 16))?;
        a.movsd_2(xmm0, qword_ptr(DATA))?;
        a.call(dword_ptr(DATA + 16))?;
        a.movsd_2(qword_ptr(DATA), xmm0)?;
        a.jmp(dword_ptr(DATA + 16))
    };
    let w = &of(&[(F, body)])[&F].words;
    let at = ips(F, body);
    assert_eq!(w.call(at[1]), ALL);
    assert_eq!(w.call(at[3]), ALL);
    assert_eq!(w.out(at[5], None), ALL.before);
}

/// A jump to a function hands over what that reads, and what the callers read after the return
/// and it may leave alone.
#[test]
fn a_jump_to_a_function() {
    let (caller, body): (Body, Body) = (
        |a| {
            a.call(F as u64)?;
            a.addss(xmm0, xmm3)?;
            a.addss(xmm0, xmm5)?;
            a.movss(dword_ptr(DATA), xmm0)?;
            a.ret()
        },
        |a| {
            for r in [xmm0, xmm1, xmm2, xmm3, xmm5] {
                a.movss(r, dword_ptr(DATA))?;
            }
            a.jmp(G as u64)
        },
    );
    let all = of(&[(0x3000, caller), (F, body), (G, G_FLOATS)]);
    assert_eq!(
        all[&F].words.out(ips(F, body)[5], Some(G)),
        x(1, 1) | x(3, 1) | x(5, 1)
    );
}

/// A divide error's handler may go on at the divide: with what is read from there on, or by it.
#[test]
fn a_divide_error() {
    let body: Body = |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.movss(xmm1, dword_ptr(DATA))?;
        a.div(ecx)?;
        a.movss(dword_ptr(DATA + 4), xmm0)?;
        a.ret()
    };
    let w = &of(&[(F, body)])[&F].words;
    assert_eq!(w.out(ips(F, body)[2], None), x(0, 1));
}

/// A call that goes on in a sibling chunk leaves the function: what is read after it has to be
/// in the CPU then.
#[test]
fn a_call_that_goes_on_in_another_chunk() {
    let body: Body = |a| {
        a.movss(xmm0, dword_ptr(DATA))?;
        a.movss(xmm2, dword_ptr(DATA))?;
        a.movss(xmm4, dword_ptr(DATA))?;
        a.call(G as u64)
    };
    let call = ips(F, body)[3];
    let next = call + 5;
    let regions = [
        chunk(F, next, true, body),
        chunk(next, F, true, |a| {
            a.addss(xmm0, xmm2)?;
            a.movss(dword_ptr(DATA), xmm0)?;
            a.ret()
        }),
        region(G, G_FLOATS),
    ];
    let whole = |pc| (pc != G).then_some(F);
    let all = with(&regions, &[], &whole);
    let h = all[&F].words.call(call);
    assert_eq!((h.before, h.rest), (x(1, 1) | x(2, 1), 0));
}

/// A place nobody asked about hands over everything.
#[test]
fn a_place_that_is_not_known() {
    let w = &of(&[(F, |a| a.ret())])[&F].words;
    assert_eq!(w.call(0x1234), ALL);
    assert_eq!(w.out(0x1234, None), ALL.before);
}
