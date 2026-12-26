//! Jumps through a table whose index is bounded somewhere before (gather/ranges.rs; deusex-web
//! issue 3429), and next to each form one that is bounded less, or not at all. Case 5 is one
//! discovery doesn't find (its start looks like text), and the only one that reads what the caller
//! has in edx. A jump that may go there and counts as having no other cases loses edx.

use super::super::tests_kept::kept_of;
use super::tests_tcexec_refused_cases::{Body, case};
use super::*;
use crate::BlockType;
use crate::codegen::Steps;
use crate::codegen::func::Partition;
use iced_x86::code_asm::*;
use iced_x86::{FlowControl, IcedError, Mnemonic};
use std::collections::HashSet;

type R = Result<(), IcedError>;

/// Where a body can go: the cases, and a return that isn't one.
struct To {
    cases: [CodeLabel; 8],
    out: CodeLabel,
}

/// The function: `body`, the cases, and the table of them at `e.table`; behind it the words of
/// `body`'s own tables (12 at most).
fn function(
    a: &mut CodeAssembler,
    e: &Env,
    body: fn(&mut CodeAssembler, &Env, &mut To) -> Result<Vec<CodeLabel>, IcedError>,
) -> R {
    let mut to = To {
        cases: [(); 8].map(|_| a.create_label()),
        out: a.create_label(),
    };
    let more = body(a, e, &mut to)?;
    for (n, l) in to.cases.iter_mut().enumerate() {
        a.set_label(l)?;
        case_of(a, n)?;
    }
    a.set_label(&mut to.out)?;
    a.mov(eax, 99)?;
    a.ret()?;
    e.labels
        .borrow_mut()
        .extend(to.cases.into_iter().chain(more));
    Ok(())
}

fn case_of(a: &mut CodeAssembler, n: usize) -> R {
    if n == 5 {
        text(a)?;
        a.mov(dword_ptr(RESULT + 0x20), edx)?;
    }
    a.mov(eax, 10 * n as u32)?;
    a.ret()
}

/// 50 51 52 53 55 68 20 20 20 00: nine printable bytes and a zero. Changes nothing.
fn text(a: &mut CodeAssembler) -> R {
    for r in [eax, ecx, edx, ebx, ebp] {
        a.push(r)?;
    }
    a.push(0x20_2020)?;
    a.lea(esp, dword_ptr(esp + 24))
}

/// eax is the run's number, 0 to 7, and ebx 3 to 0, 7 to 4.
fn caller(a: &mut CodeAssembler, e: &Env) -> R {
    for r in [ebx, esi, edi] {
        a.push(r)?;
    }
    a.imul_3(edx, edx, 77)?;
    a.call(e.at[1] as u64)?;
    for r in [edi, esi, ebx] {
        a.pop(r)?;
    }
    a.ret()
}

/// A shape: its name; each of the function's jumps and calls through a table in order: known to
/// have no other cases (y), a jump that is until codegen has the list of kept blocks (k), or not
/// (n); and its functions.
type Shape = (&'static str, &'static str, Vec<Body>);

macro_rules! shapes {
    ($($name:literal $whole:literal |$a:ident, $e:ident, $to:ident| $body:block $([$($more:expr),*])?)*) => {
        vec![$({
            #[allow(unused_variables)]
            let f: Body = |a, e| {
                function(a, e, |$a, $e, $to| {
                    $body
                    #[allow(unreachable_code)]
                    Ok(Vec::new())
                })
            };
            #[allow(unused_mut)]
            let mut fns = vec![caller as Body, f];
            $(fns.extend([$($more as Body),*]);)?
            ($name, $whole, fns)
        }),*]
    };
}

/// jmp [r*4 + table]
fn jump(a: &mut CodeAssembler, e: &Env, r: AsmRegister32) -> R {
    a.jmp(dword_ptr(r * 4 + e.table))
}

/// Ends the block, whatever it is.
fn block(a: &mut CodeAssembler) -> R {
    let mut l = a.create_label();
    a.test(ebx, ebx)?;
    a.je(l)?;
    a.set_label(&mut l)?;
    a.nop()
}

/// ret; the numbers of cases: `e.at[2] + 1` is a table of bytes.
fn bytes(a: &mut CodeAssembler, _: &Env) -> R {
    a.db(&[0xc3, 0, 1, 2, 3, 3, 2, 1, 0])
}
fn bytes_with_5(a: &mut CodeAssembler, _: &Env) -> R {
    a.db(&[0xc3, 0, 1, 2, 3, 3, 5, 1, 0])
}

/// `push k; pop ecx; cmp eax, ecx; ja`, as compilers write it for size.
fn limit_in_a_register(a: &mut CodeAssembler, e: &Env, to: &To, k: i32) -> R {
    a.push(k)?;
    a.pop(ecx)?;
    a.cmp(eax, ecx)?;
    a.ja(to.out)?;
    jump(a, e, eax)
}

/// Two ways to the jump, each with a limit.
fn two_limits(a: &mut CodeAssembler, e: &Env, to: &To, one: i32, other: i32) -> R {
    let (mut second, mut there) = (a.create_label(), a.create_label());
    a.test(bl, 1)?;
    a.je(second)?;
    a.cmp(eax, one)?;
    a.ja(to.out)?;
    a.jmp(there)?;
    a.set_label(&mut second)?;
    a.cmp(eax, other)?;
    a.ja(to.out)?;
    a.set_label(&mut there)?;
    a.nop()?;
    jump(a, e, eax)
}

/// Two ways to the jump, one with an index of 0 to 3, the other (for an odd ebx or an even one)
/// 0 to 7.
fn two_masks(a: &mut CodeAssembler, odd: bool, table: u32) -> R {
    let (mut second, mut there) = (a.create_label(), a.create_label());
    a.mov(ecx, eax)?;
    a.test(bl, 1)?;
    if odd {
        a.jne(second)?;
    } else {
        a.je(second)?;
    }
    a.and(ecx, 3)?;
    a.jmp(there)?;
    a.set_label(&mut second)?;
    a.and(ecx, 7)?;
    a.set_label(&mut there)?;
    a.nop()?;
    a.jmp(dword_ptr(ecx * 4 + table))
}

/// The same, and eight cases that are all found.
fn two_masks_and_cases(
    a: &mut CodeAssembler,
    e: &Env,
    odd: bool,
) -> Result<Vec<CodeLabel>, IcedError> {
    two_masks(a, odd, e.table + 32)?;
    let mut own = [(); 8].map(|_| a.create_label());
    for (n, l) in own.iter_mut().enumerate() {
        a.set_label(l)?;
        a.lea(eax, dword_ptr(edx + 1000 * n as u32))?;
        a.ret()?;
    }
    Ok(own.to_vec())
}

fn nothing(_: &mut CodeAssembler) -> R {
    Ok(())
}

/// A limit for a word on the stack, `then` something, and the word read again.
fn compared_in_memory(
    a: &mut CodeAssembler,
    e: &Env,
    to: &To,
    then: fn(&mut CodeAssembler) -> R,
) -> R {
    let mut l = a.create_label();
    a.sub(esp, 4)?;
    a.mov(dword_ptr(esp), eax)?;
    a.cmp(dword_ptr(esp), 3)?;
    a.jbe(l)?;
    a.add(esp, 4)?;
    a.jmp(to.out)?;
    a.set_label(&mut l)?;
    then(a)?;
    a.mov(ecx, dword_ptr(esp))?;
    a.add(esp, 4)?;
    jump(a, e, ecx)
}

/// Two tables; each case of one sets the other's index: a number, or (`leaves`) ebx for the
/// first table, whose entries 4 to 7 return.
fn each_others_index(
    a: &mut CodeAssembler,
    e: &Env,
    leaves: bool,
) -> Result<Vec<CodeLabel>, IcedError> {
    let mut jumps = [(); 2].map(|_| a.create_label());
    let mut own = [(); 12].map(|_| a.create_label());
    let mut out = a.create_label();
    a.mov(ecx, 5)?;
    a.and(eax, 3)?;
    for (n, l) in jumps.iter_mut().enumerate() {
        a.set_label(l)?;
        a.nop()?;
        a.jmp(dword_ptr(eax * 4 + e.table + 32 + 32 * n as u32))?;
    }
    for (n, l) in own.iter_mut().enumerate() {
        a.set_label(l)?;
        if (4..8).contains(&n) {
            case_of(a, n)?;
            continue;
        }
        a.dec(ecx)?;
        a.je(out)?;
        if leaves && n >= 8 {
            a.mov(eax, ebx)?;
        } else {
            a.mov(eax, (n as u32 + 1) % 4)?;
        }
        a.jmp(jumps[(n < 4) as usize])?;
    }
    a.set_label(&mut out)?;
    a.nop()?;
    a.ret()?;
    Ok(own.to_vec())
}

fn shapes() -> Vec<Shape> {
    shapes! {
        "mask" "y" |a, e, to| {
            a.and(eax, 3)?;
            block(a)?;
            jump(a, e, eax)?;
        }
        "mask_in_the_same_block" "y" |a, e, to| {
            a.and(eax, 3)?;
            jump(a, e, eax)?;
        }
        "mask_too_wide" "n" |a, e, to| {
            a.and(eax, 7)?;
            block(a)?;
            jump(a, e, eax)?;
        }
        "way_around_the_mask" "n" |a, e, to| {
            let mut l = a.create_label();
            a.test(bl, 1)?;
            a.je(l)?;
            a.and(eax, 3)?;
            a.set_label(&mut l)?;
            a.nop()?;
            jump(a, e, eax)?;
        }
        "mask_of_a_mask" "y" |a, e, to| {
            a.mov(ecx, 3)?;
            a.and(ecx, eax)?;
            block(a)?;
            jump(a, e, ecx)?;
        }
        "call_through_a_table" "y" |a, e, to| {
            a.and(eax, 3)?;
            block(a)?;
            a.call(dword_ptr(eax * 4 + e.table))?;
            a.ret()?;
        }
        "call_through_a_table_with_a_missed_entry" "n" |a, e, to| {
            a.and(eax, 7)?;
            block(a)?;
            a.call(dword_ptr(eax * 4 + e.table))?;
            a.ret()?;
        }
        "compare" "y" |a, e, to| {
            a.cmp(eax, 3)?;
            a.ja(to.out)?;
            block(a)?;
            jump(a, e, eax)?;
        }
        "compare_of_a_byte" "y" |a, e, to| {
            a.cmp(al, 3)?;
            a.ja(to.out)?;
            a.movzx(ecx, al)?;
            jump(a, e, ecx)?;
        }
        "compare_of_an_extended_byte" "y" |a, e, to| {
            a.movzx(eax, al)?;
            a.cmp(al, 3)?;
            a.ja(to.out)?;
            jump(a, e, eax)?;
        }
        // No value is both, so the jump never runs (issue 3429). The byte's bound is taken alone.
        "compares_of_a_register_and_its_byte_that_do_not_meet" "y" |a, e, to| {
            a.and(eax, 7)?;
            a.cmp(eax, 2)?;
            a.ja(to.out)?;
            a.cmp(al, 3)?;
            a.jne(to.out)?;
            a.movzx(ecx, al)?;
            jump(a, e, ecx)?;
        }
        // Guards today's behaviour, and passes without the ranges of bytes too (issue 3429): the
        // comparison bounds the index on one of the two ways only.
        "compare_of_a_byte_on_one_of_two_ways" "n" |a, e, to| {
            let mut there = a.create_label();
            a.test(bl, 1)?;
            a.je(there)?;
            a.cmp(al, 3)?;
            a.ja(to.out)?;
            a.set_label(&mut there)?;
            a.movzx(ecx, al)?;
            jump(a, e, ecx)?;
        }
        // Such a guard too: the byte isn't the one compared any more.
        "byte_written_after_the_compare" "n" |a, e, to| {
            a.cmp(al, 3)?;
            a.ja(to.out)?;
            a.add(al, 2)?;
            a.movzx(eax, al)?;
            jump(a, e, eax)?;
        }
        // Such a guard too: 0x80 to 0xff are below 3 as signed bytes.
        "signed_compare_of_a_byte" "n" |a, e, to| {
            a.cmp(al, 3)?;
            a.jg(to.out)?;
            a.movzx(eax, al)?;
            jump(a, e, eax)?;
        }
        // Whoever handles the divide error may go on with another ecx.
        "bounded_before_a_divide" "n" |a, e, to| {
            a.mov(ecx, eax)?;
            a.and(ecx, 3)?;
            a.xor(edx, edx)?;
            a.div(edi)?;
            jump(a, e, ecx)?;
        }
        "bounded_before_a_signed_divide" "n" |a, e, to| {
            a.mov(ecx, eax)?;
            a.and(ecx, 3)?;
            a.cdq()?;
            a.idiv(edi)?;
            jump(a, e, ecx)?;
        }
        // Guards today's behaviour, and passes without the divide's fix too: a bound found behind
        // the divide still counts.
        "bounded_after_a_divide" "y" |a, e, to| {
            a.mov(ecx, eax)?;
            a.xor(edx, edx)?;
            a.div(edi)?;
            a.and(ecx, 3)?;
            jump(a, e, ecx)?;
        }
        "written_after_the_compare" "n" |a, e, to| {
            a.cmp(eax, 3)?;
            a.ja(to.out)?;
            block(a)?;
            a.add(eax, 2)?;
            jump(a, e, eax)?;
        }
        // H124: the mask bounds eax, not twice eax.
        "doubled_after_the_mask" "n" |a, e, to| {
            a.and(eax, 3)?;
            a.add(eax, eax)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 4))?;
        }
        // -1 to 1.
        "signed_compare" "n" |a, e, to| {
            a.sub(eax, 1)?;
            a.cmp(eax, 1)?;
            a.jg(to.out)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 24))?;
        }
        "signed_compares" "y" |a, e, to| {
            a.cmp(eax, 0)?;
            a.jl(to.out)?;
            a.cmp(eax, 3)?;
            a.jg(to.out)?;
            jump(a, e, eax)?;
        }
        // Below 4 as an unsigned number: -4 to -1 after the subtraction.
        "below_0" "y" |a, e, to| {
            a.sub(eax, 4)?;
            a.jae(to.out)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 16))?;
        }
        "too_far_below_0" "n" |a, e, to| {
            a.sub(eax, 8)?;
            a.jae(to.out)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 32))?;
        }
        "negated" "y" |a, e, to| {
            a.cmp(eax, 4)?;
            a.jae(to.out)?;
            a.neg(eax)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 12))?;
        }
        "too_many_negated" "n" |a, e, to| {
            a.cmp(eax, 8)?;
            a.jae(to.out)?;
            a.neg(eax)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 28))?;
        }
        "limit_in_a_register" "y" |a, e, to| {
            limit_in_a_register(a, e, to, 3)?;
        }
        "too_high_a_limit_in_a_register" "n" |a, e, to| {
            limit_in_a_register(a, e, to, 7)?;
        }
        "two_limits" "y" |a, e, to| {
            two_limits(a, e, to, 1, 3)?;
        }
        "two_limits_one_too_high" "n" |a, e, to| {
            two_limits(a, e, to, 1, 7)?;
        }
        // Each of the eight indices by the wider way in one of these two (issue 3429, h103).
        "two_masks" "y" |a, e, to| {
            return two_masks_and_cases(a, e, false);
        }
        "two_masks_the_other_way_round" "y" |a, e, to| {
            return two_masks_and_cases(a, e, true);
        }
        "two_masks_and_a_missed_case" "n" |a, e, to| {
            two_masks(a, false, e.table)?;
        }
        "compared_in_memory" "y" |a, e, to| {
            compared_in_memory(a, e, to, nothing)?;
        }
        "written_after_the_compare_in_memory" "n" |a, e, to| {
            compared_in_memory(a, e, to, |a| a.mov(dword_ptr(esp), ebx))?;
        }
        "byte_table" "y" |a, e, to| {
            a.cmp(eax, 7)?;
            a.ja(to.out)?;
            a.movzx(ecx, byte_ptr(eax + e.at[2] + 1))?;
            jump(a, e, ecx)?;
        } [bytes]
        "byte_table_with_5" "n" |a, e, to| {
            a.cmp(eax, 7)?;
            a.ja(to.out)?;
            a.movzx(ecx, byte_ptr(eax + e.at[2] + 1))?;
            jump(a, e, ecx)?;
        } [bytes_with_5]
        "byte_table_to_the_low_byte" "y" |a, e, to| {
            a.cmp(eax, 7)?;
            a.ja(to.out)?;
            a.xor(ecx, ecx)?;
            a.mov(cl, byte_ptr(eax + e.at[2] + 1))?;
            jump(a, e, ecx)?;
        } [bytes]
        // ecx is 0 on one way, and anything on the other.
        "low_byte_of_anything_on_one_way" "n" |a, e, to| {
            let mut l = a.create_label();
            a.and(eax, 7)?;
            a.test(bl, 1)?;
            a.je(l)?;
            a.xor(ecx, ecx)?;
            a.set_label(&mut l)?;
            a.mov(cl, byte_ptr(eax + e.at[2] + 1))?;
            jump(a, e, ecx)?;
        } [bytes]
        // The byte read is 0.
        "second_byte_read" "n" |a, e, to| {
            a.mov(ecx, eax)?;
            a.and(ecx, 3)?;
            a.mov(ch, byte_ptr(e.at[2] + 1))?;
            jump(a, e, ecx)?;
        } [bytes]
        "low_word_read" "n" |a, e, to| {
            a.push(eax)?;
            a.xor(ecx, ecx)?;
            a.mov(cx, word_ptr(esp))?;
            a.add(esp, 4)?;
            jump(a, e, ecx)?;
        }
        "low_byte_of_anything" "n" |a, e, to| {
            a.cmp(eax, 7)?;
            a.ja(to.out)?;
            a.mov(cl, byte_ptr(eax + e.at[2] + 1))?;
            jump(a, e, ecx)?;
        } [bytes]
        // What ends a range.
        "low_byte_changed" "n" |a, e, to| {
            a.and(eax, 3)?;
            a.add(al, 2)?;
            jump(a, e, eax)?;
        }
        "low_word_changed" "n" |a, e, to| {
            a.and(eax, 3)?;
            a.add(ax, 2)?;
            jump(a, e, eax)?;
        }
        "exchanged" "n" |a, e, to| {
            a.mov(ecx, 3)?;
            a.and(ecx, ebx)?;
            a.xchg(ecx, eax)?;
            jump(a, e, ecx)?;
        }
        "moved_conditionally" "n" |a, e, to| {
            a.mov(ecx, 3)?;
            a.and(ecx, eax)?;
            a.cmp(eax, 4)?;
            a.cmovae(ecx, eax)?;
            jump(a, e, ecx)?;
        }
        // 1 or 2 before, 0 or 1 after.
        "loop_counts_down" "n" |a, e, to| {
            let mut l = a.create_label();
            a.mov(ecx, 1)?;
            a.and(ecx, eax)?;
            a.inc(ecx)?;
            a.loop_(l)?;
            a.set_label(&mut l)?;
            a.nop()?;
            a.jmp(dword_ptr(ecx * 4 + e.table + 20))?;
        }
        "rep_counts_down" "n" |a, e, to| {
            a.mov(ecx, 1)?;
            a.and(ecx, eax)?;
            a.inc(ecx)?;
            a.rep().stosb()?;
            a.jmp(dword_ptr(ecx * 4 + e.table + 20))?;
        }
        "call" "n" |a, e, to| {
            a.and(ebx, 3)?;
            a.call(e.at[2] as u64)?;
            jump(a, e, ebx)?;
        } [|a, _| {
            a.add(ebx, 2)?;
            a.ret()
        }]
        "step" "n" |a, e, to| {
            a.and(eax, 3)?;
            a.verr(cx)?;
            jump(a, e, eax)?;
        }
        "entered_from_outside" "yn" |a, e, to| {
            let mut l = a.create_label();
            a.test(bl, 1)?;
            a.je(l)?;
            a.and(eax, 3)?;
            jump(a, e, eax)?;
            a.set_label(&mut l)?;
            a.jmp(e.at[2] as u64)?;
        } [|a, e| jump(a, e, eax)]
        // A call comes back between the mask and the jump. The mask leads past that.
        "return_address_beside_a_mask" "n" |a, e, to| {
            let (mut other, mut there) = (a.create_label(), a.create_label());
            a.test(bl, 1)?;
            a.je(other)?;
            a.and(eax, 3)?;
            a.jmp(there)?;
            a.set_label(&mut other)?;
            a.call(e.at[2] as u64)?;
            a.nop()?;
            a.set_label(&mut there)?;
            a.nop()?;
            jump(a, e, eax)?;
        } [|a, _| a.ret()]
        // The other function returns to an address it was given on the stack, 2 bytes from the
        // start.
        "pushed_address_behind_a_mask" "n" |a, e, to| {
            let (mut start, mut back, mut other) =
                (a.create_label(), a.create_label(), a.create_label());
            a.jmp(start)?;
            a.set_label(&mut back)?;
            a.nop()?;
            jump(a, e, eax)?;
            a.set_label(&mut start)?;
            a.test(bl, 1)?;
            a.je(other)?;
            a.and(eax, 3)?;
            a.jmp(back)?;
            a.set_label(&mut other)?;
            a.push(e.at[1] + 2)?;
            a.jmp(e.at[2] as u64)?;
        } [|a, _| a.ret()]
        // Dispatch enters the loop of a function that may be left in the interpreter.
        "loop_entered_from_the_interpreter" "k" |a, e, to| {
            let (mut l, mut trap) = (a.create_label(), a.create_label());
            a.and(eax, 3)?;
            a.mov(ecx, 2)?;
            a.set_label(&mut l)?;
            a.dec(ecx)?;
            a.jne(l)?;
            a.test(ebx, ebx)?;
            a.js(trap)?;
            jump(a, e, eax)?;
            a.set_label(&mut trap)?;
            a.int3()?;
        }
        // Case 5 goes on behind the mask with another index: in the interpreter, and through the
        // table too, as dispatch doesn't enter there.
        "missed_case_behind_a_mask" "ny" |a, e, to| {
            let (mut l, mut five) = (a.create_label(), a.create_label());
            a.jmp(dword_ptr(eax * 4 + e.table + 32))?;
            a.set_label(&mut five)?;
            a.and(eax, 3)?;
            a.set_label(&mut l)?;
            a.nop()?;
            jump(a, e, eax)?;
            let mut own = [five; 8];
            let mut missed = a.create_label();
            a.set_label(&mut missed)?;
            text(a)?;
            a.mov(eax, 5)?;
            a.jmp(l)?;
            own[5] = missed;
            return Ok(own.to_vec());
        }
        // The missed case is a block of the function, in front of the second jump.
        "missed_case_inside" "ny" |a, e, to| {
            let (mut other, mut inside) = (a.create_label(), a.create_label());
            a.test(bl, 1)?;
            a.jne(other)?;
            a.jmp(dword_ptr(eax * 4 + e.table + 32))?;
            a.set_label(&mut other)?;
            a.and(eax, 3)?;
            a.set_label(&mut inside)?;
            text(a)?;
            jump(a, e, eax)?;
            let mut own = [other; 8];
            own[4] = inside;
            own[5] = inside;
            return Ok(own.to_vec());
        }
        "tables_that_bound_each_other" "yy" |a, e, to| {
            return each_others_index(a, e, false);
        }
        // The second one's index is set by every compiled way to it.
        "one_of_two_tables_unbounded" "ny" |a, e, to| {
            return each_others_index(a, e, true);
        }
    }
}

/// Bounds that don't meet are of a path that never runs, not of a table with fewer than no entries.
#[test]
fn a_table_has_no_entries_between_bounds_that_do_not_meet() {
    let p = program(vec![case("ret", &[], &[|a, _| a.ret()])]);
    let s = gathered(&p, None, true);
    let entries = |index| crate::gather::ranges::entries(&s.module, &s.mem, TABLES, index);
    assert_eq!(entries((4, 4)), Some(TABLES + 16..TABLES + 20));
    assert_eq!(entries((5, 4)), None);
}

#[test]
fn a_bounded_jump_has_no_other_cases() {
    in_child("ranges::child", &[]);
}

#[test]
#[ignore = "a_bounded_jump_has_no_other_cases runs it, with tc's environment"]
fn child() {
    let Some(out) = std::env::var_os("TC_REFUSED_OUT").map(PathBuf::from) else {
        return;
    };
    // Room for the tables (16 bytes a case), and zeros, no entries, on both sides of each.
    let between = || [(); 5].map(|_| case("between", &[], &[|a, _| a.ret()]));
    let mut v = Vec::from(between());
    let mut want = vec![""; 5];
    for (name, whole, fns) in shapes() {
        v.push(case(name, &[], &fns));
        v.extend(between());
        want.push(whole);
        want.extend([""; 5]);
    }
    let p = program(v);
    let mut bad = Vec::new();

    let mut s = gathered(&p, Some(Steps::default()), true);
    // Each jump and call through a pointer, and whether it is a call.
    let sites: BTreeMap<u32, bool> = (s.blocks.values())
        .filter_map(|b| match &b.ty {
            BlockType::Instrs(is) => is.last(),
            _ => None,
        })
        .filter_map(|i| match i.iced.flow_control() {
            FlowControl::IndirectBranch => Some((i.ip.to_addr(), false)),
            FlowControl::IndirectCall => Some((i.ip.to_addr(), true)),
            _ => None,
        })
        .collect();
    // Those whose table is known to have no other entries. A jump without targets is dispatched,
    // wherever it goes.
    let whole = |s: &State, rust: fn(&Partition) -> HashSet<u32>| -> HashSet<u32> {
        let (mut part, kept) = kept_of(s, None);
        let (steps, rust) = (s.ir_steps.as_ref(), rust(&part));
        let wasm = kept.for_wasm(&part, &s.blocks);
        let (module, mem) = (&s.module, &s.mem);
        let calls = kept.recheck_tables(module, mem, steps, &s.blocks, &wasm, &rust, &mut part);
        (sites.iter())
            .filter(|&(at, &call)| match call {
                true => calls.contains(at),
                false => s.jump_targets.contains_key(at) && !part.incomplete_jumps.contains(at),
            })
            .map(|(&at, _)| at)
            .collect()
    };
    let known = whole(&s, |_| HashSet::new());
    // Functions in Rust mode, enterable at every block.
    let rust = whole(&s, |part| part.funcs.iter().map(|f| f.entry).collect());
    for (k, c) in p.cases.iter().enumerate() {
        let end = p.at.get(k + 1).map_or(u32::MAX, |a| a[0]);
        let own = || sites.range(p.at[k][0]..end);
        let before = |at| s.jump_targets.contains_key(at) && !s.incomplete_jumps.contains(at);
        let got: String = own()
            .map(|(at, &call)| match known.contains(at) {
                true => 'y',
                false if !call && before(at) => 'k',
                false => 'n',
            })
            .collect();
        if got != want[k] {
            bad.push(format!("{}: {got}, not {}", c.name, want[k]));
        }
        let got = own().any(|(at, _)| rust.contains(at));
        // Only where the mask is in the jump's own block. In the last two the missed case leads to
        // code tc doesn't know, or behind the mask in that block: no block of the function either.
        let same_block = [
            "mask_in_the_same_block",
            "bounded_after_a_divide",
            "entered_from_outside",
            "missed_case_behind_a_mask",
            "missed_case_inside",
        ];
        if got != same_block.contains(&c.name) {
            bad.push(format!("{}: {got} in Rust mode", c.name));
        }
    }

    // An instruction the program may write to, in each of these three: the mask, the branch, the
    // jump itself. No other function changes.
    let mut hit = HashSet::new();
    for (name, m) in [
        ("mask_in_the_same_block", Mnemonic::And),
        ("compare", Mnemonic::Ja),
        ("mask", Mnemonic::Jmp),
    ] {
        let k = p.cases.iter().position(|c| c.name == name).unwrap();
        let own = p.at[k][1]..p.at[k + 1][0];
        let code = (s.blocks.values()).filter_map(|b| match &b.ty {
            BlockType::Instrs(is) => Some(is),
            _ => None,
        });
        let i = (code.flatten().map(|i| i.iced))
            .find(|i| own.contains(&i.ip32()) && i.mnemonic() == m)
            .unwrap();
        hit.extend(sites.range(own).map(|(&at, _)| at));
        let Module::Windows(m) = &mut s.module else {
            unreachable!()
        };
        m.writable.push(i.ip32()..i.ip32() + 1);
    }
    let left: HashSet<u32> = known.difference(&hit).copied().collect();
    if hit.len() != 3 || whole(&s, |_| HashSet::new()) != left {
        bad.push("rewritten".into());
    }
    if let Module::Windows(m) = &mut s.module {
        m.writable.clear();
    }

    s.generate(false, true, false, out.to_str().unwrap())
        .unwrap();
    if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
        let l = load(&out);
        for (c, at) in p.cases.iter().zip(&p.at) {
            if !at[..at.len().min(2)].iter().all(|a| l.owner[a].is_some()) {
                bad.push(format!("{}: not compiled", c.name));
            }
        }
        bad.extend(run_all(&p, l));
    }
    assert!(bad.is_empty(), "\n{}", bad.join("\n"));
}
