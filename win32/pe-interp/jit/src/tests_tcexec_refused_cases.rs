//! Functions tc's analyses refuse or guess about, with their callers (deusex-web issue 3010):
//! written for these tests, each after a shape the report (doc/tcir-refusals/refusals.py) finds
//! in real programs. A refused function takes a general path; its caller is where a wrong guess
//! about it does harm.
//!
//! Two harnesses run every case and compare it with the host's CPU (tests_tcexec_refused_cpu.rs):
//! theseus-jit's (tests_tcexec_refused.rs) one function at a time, the others interpreted,
//! recorded for the wasm corpus too; and tc's (tc/src/codegen/tests_refused.rs) all of a case's
//! functions together, translated by the whole of tc. The second also checks which analysis
//! refuses which function, and why, against doc/tcir-refusals/cases.tsv: an analysis that gets
//! better changes that file.
//!
//! What a case compares: the registers, the x87 stack and control word at the end, the DATA
//! window and the stack at and above ESP. Never the stack below ESP, popped x87 values, or flags
//! (`Case::flags` says when they are the result). x87 cases use the C library's control word, 53
//! bits to nearest, or change the rounding themselves around a conversion to integer.

use std::cell::RefCell;
use std::rc::Rc;

use iced_x86::IcedError;
use iced_x86::code_asm::*;

use super::tests_tcexec_refused_cpu::Regs;

type R = Result<(), IcedError>;

/// Where a function finds the others.
#[derive(Clone)]
pub struct Env {
    /// The case's functions.
    pub at: Vec<u32>,
    /// A jump table (4 entries at most): the harness fills it with `labels`, in order.
    pub table: u32,
    pub labels: Rc<RefCell<Vec<CodeLabel>>>,
}

pub type Body = fn(&mut CodeAssembler, &Env) -> R;

pub struct Case {
    pub name: &'static str,
    /// The first is entered from outside.
    pub fns: Vec<Body>,
    /// The functions theseus-jit runs alone, the others interpreted: (function, x87 values on
    /// the stack at its start). None where a function doesn't return to its caller: its
    /// interpreter counts calls and returns. tc's run always starts at the first function.
    pub alone: &'static [(usize, usize)],
    /// Those of them that end by a jump to another function in some runs.
    pub jumps: &'static [usize],
    /// The arithmetic flags are part of the result.
    pub flags: bool,
}

/// Where the data window, the stack and the address the first function returns to are, and the
/// stack the runs may use: theseus-jit's harness's.
pub const DATA: u32 = 0xc_0000;
pub const DATA_LEN: u32 = 0x200;
pub const STACK: u32 = 0xf_0000;
pub const STACK_LO: u32 = STACK - 0x200;
pub const DONE: u32 = 0xe_e000;

/// The runs of each case.
pub const RUNS: usize = 8;

/// Run `k`'s start, with `depth` values on the x87 stack: the data window (32 integers, 8
/// doubles at 0x80, 0.0 and 1.0 at 0xc0, then from 0x100 on a pattern the functions write over),
/// the return address and four words above it, and the registers (esi and edi the two halves of
/// the data window).
pub fn start(mem: &mut [u8], k: usize, depth: usize) -> Regs {
    let mut b = Vec::new();
    for n in 0..32u32 {
        let v = (n * 37 + k as u32 * 101) % 251;
        let v = if n < 16 { v.wrapping_sub(100) } else { v << 20 };
        b.extend(v.to_le_bytes());
    }
    let x = [1.5, -2.25, 0.1, 12345.678, -3.75, 1.0 / 3.0, 7.0, -0.625f64];
    for n in 0..8 {
        b.extend(x[(n + k) % 8].to_le_bytes());
    }
    b.extend(0f64.to_le_bytes());
    b.extend(1f64.to_le_bytes());
    b.resize(0x100, 0);
    b.extend((0..0x100u32).map(|n| (n * 7 + k as u32) as u8));
    mem[DATA as usize..][..DATA_LEN as usize].copy_from_slice(&b);
    let mut push = |n: u32, v: u32| {
        mem[(STACK + 4 * n) as usize..][..4].copy_from_slice(&v.to_le_bytes());
    };
    push(0, DONE);
    for n in 1..5 {
        push(n, 0x0101_0101 * n + k as u32);
    }
    let (n, scratch) = (k as u32, 0x1234_5678u32.wrapping_mul(k as u32 + 1));
    Regs {
        gpr: [
            n,
            n % 5 + 1,
            scratch,
            n ^ 3,
            STACK,
            0x0bad_f00d,
            DATA,
            DATA + 0x100,
        ],
        flags: 0,
        cw: 0x027f,
        st: (0..depth).map(|n| 2.5 * (n + k + 1) as f64).collect(),
    }
}

/// The integers and doubles of `data`, through esi.
fn int(n: usize) -> AsmMemoryOperand {
    dword_ptr(esi + 4 * n as i32)
}
fn real(n: usize) -> AsmMemoryOperand {
    qword_ptr(esi + 0x80 + 8 * n as i32)
}

/// `body` with the rounding mode `rc` (1 down, 2 up, 3 to zero), as the C library's floor, ceil
/// and _ftol set it: from the caller's control word, back to it afterwards. In a frame with
/// [ebp-10h] free for `body`.
fn rounding(a: &mut CodeAssembler, rc: i32, body: fn(&mut CodeAssembler) -> R) -> R {
    a.push(ebp)?;
    a.mov(ebp, esp)?;
    a.sub(esp, 16)?;
    a.fnstcw(word_ptr(ebp - 2))?;
    a.movzx(eax, word_ptr(ebp - 2))?;
    a.and(eax, 0xf3ff)?;
    a.or(eax, rc << 10)?;
    a.mov(word_ptr(ebp - 4), ax)?;
    a.fldcw(word_ptr(ebp - 4))?;
    body(a)?;
    a.fldcw(word_ptr(ebp - 2))?;
    a.leave()?;
    a.ret()
}

/// The refused function (at[1]) gets values in ecx and edx and its register results are used,
/// in a loop: what a caller of a function with a register calling convention looks like.
fn calls_in_a_loop(a: &mut CodeAssembler, e: &Env) -> R {
    let mut again = a.create_label();
    a.push(ebx)?;
    a.mov(ebx, 3)?;
    a.xor(ecx, ecx)?;
    a.set_label(&mut again)?;
    a.mov(edx, dword_ptr(esi + ebx * 4))?;
    a.call(e.at[1] as u64)?;
    a.add(ecx, eax)?;
    a.xor(ecx, edx)?;
    a.dec(ebx)?;
    a.jnz(again)?;
    a.mov(dword_ptr(edi), ecx)?;
    a.pop(ebx)?;
    a.ret()
}

fn case(name: &'static str, alone: &'static [(usize, usize)], fns: &[Body]) -> Case {
    Case {
        name,
        fns: fns.to_vec(),
        alone,
        jumps: &[],
        flags: false,
    }
}

pub fn cases() -> Vec<Case> {
    let mut v = x87_stack();
    v.extend(x87_results());
    v.extend(control_word());
    v.extend(register_calls());
    v.extend(stack());
    v
}

/// The static x87 depth.
fn x87_stack() -> Vec<Case> {
    vec![
        // A value waits on the x87 stack while an integer function runs.
        case(
            "x87_kept_over_a_call",
            &[(0, 0)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi + 8), eax)?;
                    a.fadd(real(1))?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(eax, int(1))?;
                    a.imul_2(eax, int(2))?;
                    a.ret()
                },
            ],
        ),
        // The callee looks at the caller's value and leaves it.
        case(
            "x87_callee_examines_st0",
            &[(0, 0), (1, 1)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.call(e.at[1] as u64)?;
                    a.and(eax, 0x4700)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fxam()?;
                    a.fnstsw(ax)?;
                    a.ret()
                },
            ],
        ),
        // The callee takes its argument in st(0) and leaves its result there (_CIsqrt's
        // convention).
        case(
            "x87_argument_in_st0",
            &[(0, 0), (1, 1)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.call(e.at[1] as u64)?;
                    a.fadd(real(1))?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fmul_2(st0, st0)?;
                    a.fsqrt()?;
                    a.ret()
                },
            ],
        ),
        // The callee pops the caller's value.
        case(
            "x87_callee_pops",
            &[(0, 0), (1, 1)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.call(e.at[1] as u64)?;
                    a.fld(real(1))?;
                    a.fstp(qword_ptr(edi + 8))?;
                    a.ret()
                },
                |a, _| {
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
            ],
        ),
        // A result on one path only.
        case(
            "x87_returns_at_two_depths",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    let mut none = a.create_label();
                    a.call(e.at[1] as u64)?;
                    a.test(eax, eax)?;
                    a.jz(none)?;
                    a.fstp(qword_ptr(edi))?;
                    a.set_label(&mut none)?;
                    a.mov(dword_ptr(edi + 8), eax)?;
                    a.ret()
                },
                |a, _| {
                    let mut none = a.create_label();
                    a.mov(eax, ecx)?;
                    a.and(eax, 1)?;
                    a.jz(none)?;
                    a.fld(real(2))?;
                    a.ret()?;
                    a.set_label(&mut none)?;
                    a.ret()
                },
            ],
        ),
        // A jump to another function through a table in data, with the value on the stack.
        Case {
            jumps: &[0],
            ..case(
                "x87_kept_over_a_computed_jump",
                &[(0, 0)],
                &[
                    |a, e| {
                        let mut own = a.create_label();
                        a.mov(dword_ptr(edi + 0x20), e.at[1])?;
                        a.mov(dword_ptr(edi + 0x24), e.at[2])?;
                        a.and(ecx, 1)?;
                        a.fld(real(0))?;
                        a.cmp(edx, 5)?;
                        a.je(own)?;
                        a.jmp(dword_ptr(edi + ecx * 4 + 0x20))?;
                        a.set_label(&mut own)?;
                        a.fadd(real(1))?;
                        a.fstp(qword_ptr(edi))?;
                        a.ret()
                    },
                    |a, _| {
                        a.fmul(real(1))?;
                        a.fstp(qword_ptr(edi))?;
                        a.ret()
                    },
                    |a, _| {
                        a.fstp(qword_ptr(edi + 8))?;
                        a.ret()
                    },
                ],
            )
        },
        // A known jump table, the value live into every arm.
        case(
            "x87_kept_over_a_jump_table",
            &[(0, 0)],
            &[|a, e| {
                let mut arm = [a.create_label(), a.create_label(), a.create_label()];
                let mut end = a.create_label();
                a.fld(real(0))?;
                a.cmp(eax, 2)?;
                a.ja(end)?;
                a.jmp(dword_ptr(eax * 4 + e.table as i32))?;
                for (n, l) in arm.iter_mut().enumerate() {
                    a.set_label(l)?;
                    e.labels.borrow_mut().push(*l);
                    match n {
                        0 => a.fadd(real(1))?,
                        1 => a.fmul(real(1))?,
                        _ => a.fsub(real(1))?,
                    }
                    a.jmp(end)?;
                }
                a.set_label(&mut end)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }],
        ),
        // fsincos and fptan push only for an operand in range.
        case(
            "x87_push_in_range_only",
            &[(0, 0)],
            &[|a, _| {
                a.fld(qword_ptr(esi + 0xc0))?;
                a.fsincos()?;
                a.fstp(qword_ptr(edi))?;
                a.fstp(qword_ptr(edi + 8))?;
                a.fld(qword_ptr(esi + 0xc0))?;
                a.fptan()?;
                a.fstp(qword_ptr(edi + 16))?;
                a.fstp(qword_ptr(edi + 24))?;
                a.ret()
            }],
        ),
        // A path that would overflow the stack, and never runs.
        case(
            "x87_nine_values_on_a_dead_path",
            &[(0, 0)],
            &[|a, _| {
                let mut skip = a.create_label();
                for n in 0..5 {
                    a.fld(real(n))?;
                }
                a.cmp(ebx, 1000)?;
                a.jb(skip)?;
                for _ in 0..4 {
                    a.fld1()?;
                }
                for _ in 0..4 {
                    a.faddp(st1, st0)?;
                }
                a.set_label(&mut skip)?;
                for _ in 0..4 {
                    a.faddp(st1, st0)?;
                }
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }],
        ),
        // A loop that pushes, and one that adds up what it pushed.
        case(
            "x87_pushes_in_a_loop",
            &[(0, 0)],
            &[|a, _| {
                let (mut push, mut add, mut end) =
                    (a.create_label(), a.create_label(), a.create_label());
                a.mov(eax, ecx)?;
                a.set_label(&mut push)?;
                a.fld(qword_ptr(esi + eax * 8 + 0x78))?;
                a.dec(eax)?;
                a.jnz(push)?;
                a.set_label(&mut add)?;
                a.dec(ecx)?;
                a.jz(end)?;
                a.fsubp(st1, st0)?;
                a.jmp(add)?;
                a.set_label(&mut end)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }],
        ),
        // Two paths meet, one with a value to drop.
        case(
            "x87_paths_meet_uneven",
            &[(0, 0)],
            &[|a, _| {
                let (mut one, mut end) = (a.create_label(), a.create_label());
                a.fld(real(0))?;
                a.test(ecx, 1)?;
                a.jz(one)?;
                a.fld(real(1))?;
                a.set_label(&mut one)?;
                a.test(ecx, 1)?;
                a.jz(end)?;
                a.faddp(st1, st0)?;
                a.set_label(&mut end)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }],
        ),
        // A tail call with the argument in st(0).
        Case {
            jumps: &[1],
            ..case(
                "x87_tail_jump_with_a_value",
                &[(0, 0), (1, 0)],
                &[
                    |a, e| {
                        a.call(e.at[1] as u64)?;
                        a.fstp(qword_ptr(edi))?;
                        a.ret()
                    },
                    |a, e| {
                        a.fld(real(0))?;
                        a.jmp(e.at[2] as u64)
                    },
                    |a, _| {
                        a.fadd(real(1))?;
                        a.ret()
                    },
                ],
            )
        },
        // The callee reads the caller's value under its own.
        case(
            "x87_reads_the_callers_value",
            &[(0, 0), (1, 1)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.call(e.at[1] as u64)?;
                    a.fstp(qword_ptr(edi))?;
                    a.fstp(qword_ptr(edi + 8))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(1))?;
                    a.fadd_2(st0, st1)?;
                    a.ret()
                },
            ],
        ),
        // fninit empties the stack on the way to a join.
        case(
            "x87_fninit_drops_a_value",
            &[(0, 0)],
            &[|a, _| {
                let mut end = a.create_label();
                a.fld1()?;
                a.fld1()?;
                a.fstp(st0)?;
                a.fninit()?;
                a.fldz()?;
                a.test(ecx, ecx)?;
                a.jz(end)?;
                a.nop()?;
                a.set_label(&mut end)?;
                a.fstp(qword_ptr(edi))?;
                a.ret()
            }],
        ),
        // A result compared through the status word.
        case(
            "x87_compare_through_a_call",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    let mut above = a.create_label();
                    a.call(e.at[1] as u64)?;
                    a.fcomp(real(1))?;
                    a.fnstsw(ax)?;
                    a.test(ah, 0x41)?;
                    a.mov(eax, 0)?;
                    a.jz(above)?;
                    a.mov(eax, 1)?;
                    a.set_label(&mut above)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.fabs()?;
                    a.ret()
                },
            ],
        ),
    ]
}

/// What a call leaves on the x87 stack, guessed from the code after it.
fn x87_results() -> Vec<Case> {
    vec![
        // Through a pointer: no result, and none taken.
        case(
            "x87_pointer_call_without_a_result",
            &[(0, 0)],
            &[
                |a, e| {
                    a.mov(eax, e.at[1])?;
                    a.call(eax)?;
                    a.fld(real(0))?;
                    a.fadd(real(1))?;
                    a.fstp(qword_ptr(edi + 8))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(dword_ptr(edi), 7)?;
                    a.ret()
                },
            ],
        ),
        // Through a pointer: a result, and it is stored.
        case(
            "x87_pointer_call_with_a_result",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(dword_ptr(edi + 0x20), e.at[1])?;
                    a.call(dword_ptr(edi + 0x20))?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.fsub(real(1))?;
                    a.ret()
                },
            ],
        ),
        // No result, but the caller goes on with a value of its own: it looks like one.
        case(
            "x87_own_value_after_a_pointer_call",
            &[(0, 0)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.mov(eax, e.at[1])?;
                    a.call(eax)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(eax, int(3))?;
                    a.ret()
                },
            ],
        ),
        // A result that isn't used first: it looks like none.
        case(
            "x87_result_used_later",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(eax, e.at[1])?;
                    a.call(eax)?;
                    a.fld(real(1))?;
                    a.faddp(st1, st0)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.ret()
                },
            ],
        ),
        // The same through two calls: the first result waits while the second function runs.
        case(
            "x87_two_pointer_results",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(eax, e.at[1])?;
                    a.call(eax)?;
                    a.mov(eax, e.at[2])?;
                    a.call(eax)?;
                    a.fdivp(st1, st0)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(1))?;
                    a.ret()
                },
            ],
        ),
        // Two results at once.
        case(
            "x87_two_results",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.call(e.at[1] as u64)?;
                    a.fsubp(st1, st0)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.fld(real(1))?;
                    a.ret()
                },
            ],
        ),
        // The same through a pointer.
        case(
            "x87_two_results_through_a_pointer",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(eax, e.at[1])?;
                    a.call(eax)?;
                    a.fmulp(st1, st0)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.fld(real(1))?;
                    a.ret()
                },
            ],
        ),
        // A callee that recurses with its partial result on the stack.
        case(
            "x87_recursion",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.call(e.at[1] as u64)?;
                    a.fstp(qword_ptr(edi))?;
                    a.ret()
                },
                |a, e| {
                    let mut last = a.create_label();
                    a.dec(ecx)?;
                    a.js(last)?;
                    a.fld(qword_ptr(esi + ecx * 8 + 0x80))?;
                    a.call(e.at[1] as u64)?;
                    a.faddp(st1, st0)?;
                    a.ret()?;
                    a.set_label(&mut last)?;
                    a.fldz()?;
                    a.ret()
                },
            ],
        ),
    ]
}

/// Code that changes the x87 rounding, and what runs under it.
fn control_word() -> Vec<Case> {
    vec![
        // _ftol: chops, in a function of its own, its argument in st(0).
        case(
            "round_ftol",
            &[(0, 0), (1, 1)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.mov(dword_ptr(edi + 4), edx)?;
                    a.fld(real(1))?;
                    a.fistp(dword_ptr(edi + 8))?;
                    a.ret()
                },
                |a, _| {
                    rounding(a, 3, |a| {
                        a.fistp(qword_ptr(ebp - 16))?;
                        a.mov(eax, dword_ptr(ebp - 16))?;
                        a.mov(edx, dword_ptr(ebp - 12))
                    })
                },
            ],
        ),
        case(
            "round_floor_and_ceil",
            &[(0, 0), (1, 1), (2, 1)],
            &[
                |a, e| {
                    for n in 0..4 {
                        a.fld(real(n))?;
                        a.call(e.at[1 + n % 2] as u64)?;
                        a.fstp(qword_ptr(edi + 8 * n as i32))?;
                    }
                    a.ret()
                },
                |a, _| rounding(a, 1, |a| a.frndint()),
                |a, _| rounding(a, 2, |a| a.frndint()),
            ],
        ),
        // A function that sets the rounding for its caller, and one that puts it back.
        case(
            "round_set_by_a_callee",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.push(ecx)?;
                    a.fnstcw(word_ptr(esp))?;
                    a.call(e.at[1] as u64)?;
                    a.fld(real(0))?;
                    a.fistp(dword_ptr(edi))?;
                    a.fld(real(1))?;
                    a.frndint()?;
                    a.fldcw(word_ptr(esp))?;
                    a.pop(ecx)?;
                    a.fstp(qword_ptr(edi + 8))?;
                    a.fld(real(0))?;
                    a.fistp(dword_ptr(edi + 4))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(word_ptr(edi + 0x40), 0x067f)?;
                    a.fldcw(word_ptr(edi + 0x40))?;
                    a.ret()
                },
            ],
        ),
        // The same through a pointer, which a module's analysis can't follow.
        case(
            "round_set_through_a_pointer",
            &[(0, 0)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.fistp(dword_ptr(edi))?;
                    a.mov(eax, e.at[1])?;
                    a.call(eax)?;
                    a.fld(real(0))?;
                    a.fistp(dword_ptr(edi + 4))?;
                    a.mov(word_ptr(edi + 0x40), 0x027f)?;
                    a.fldcw(word_ptr(edi + 0x40))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(word_ptr(edi + 0x40), 0x0a7f)?;
                    a.fldcw(word_ptr(edi + 0x40))?;
                    a.ret()
                },
            ],
        ),
        // A caller rounds up around a call; the callee rounds by the mode it is given.
        case(
            "round_kept_over_a_call",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(word_ptr(edi + 0x40), 0x0a7f)?;
                    a.fldcw(word_ptr(edi + 0x40))?;
                    a.call(e.at[1] as u64)?;
                    a.mov(word_ptr(edi + 0x40), 0x027f)?;
                    a.fldcw(word_ptr(edi + 0x40))?;
                    a.call(e.at[1] as u64)?;
                    a.add(dword_ptr(edi + 4), eax)?;
                    a.ret()
                },
                |a, _| {
                    a.fld(real(0))?;
                    a.fistp(dword_ptr(edi))?;
                    a.mov(eax, dword_ptr(edi))?;
                    a.add(dword_ptr(edi + 8), eax)?;
                    a.ret()
                },
            ],
        ),
        // Division and a computed jump between two roundings.
        case(
            "round_around_a_division",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.fld(real(0))?;
                    a.frndint()?;
                    a.fstp(qword_ptr(edi))?;
                    a.call(e.at[1] as u64)?;
                    a.fld(real(1))?;
                    a.frndint()?;
                    a.fstp(qword_ptr(edi + 8))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(eax, int(20))?;
                    a.xor(edx, edx)?;
                    a.mov(ecx, 7)?;
                    a.div(ecx)?;
                    a.ret()
                },
            ],
        ),
        Case {
            jumps: &[1],
            ..case(
                "round_after_a_jump_through_a_register",
                &[(0, 0), (1, 0)],
                &[
                    |a, e| {
                        a.call(e.at[1] as u64)?;
                        a.fld(real(1))?;
                        a.fistp(dword_ptr(edi + 4))?;
                        a.ret()
                    },
                    |a, e| {
                        a.mov(eax, e.at[2])?;
                        a.jmp(eax)
                    },
                    |a, _| {
                        a.fld(real(0))?;
                        a.fistp(dword_ptr(edi))?;
                        a.ret()
                    },
                ],
            )
        },
        // A trap no run reaches.
        case(
            "round_with_a_trap_on_a_dead_path",
            &[(0, 0)],
            &[
                |a, e| {
                    a.call(e.at[1] as u64)?;
                    a.fld(real(1))?;
                    a.fistp(dword_ptr(edi + 4))?;
                    a.ret()
                },
                |a, _| {
                    let mut fine = a.create_label();
                    a.test(esi, esi)?;
                    a.jnz(fine)?;
                    a.int3()?;
                    a.set_label(&mut fine)?;
                    a.fld(real(0))?;
                    a.fistp(dword_ptr(edi))?;
                    a.ret()
                },
            ],
        ),
    ]
}

/// Functions a caller could pass values to and get them from in registers, but for one thing.
fn register_calls() -> Vec<Case> {
    vec![
        // Calls another function.
        case(
            "regs_callee_calls",
            &[(0, 0), (1, 0)],
            &[
                calls_in_a_loop,
                |a, e| {
                    a.push(ecx)?;
                    a.call(e.at[2] as u64)?;
                    a.pop(ecx)?;
                    a.add(eax, ecx)?;
                    a.ret()
                },
                |a, _| {
                    a.lea(eax, dword_ptr(edx + edx * 2))?;
                    a.ret()
                },
            ],
        ),
        // Divides.
        case(
            "regs_callee_divides",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.push(ecx)?;
                a.mov(eax, edx)?;
                a.and(eax, 0xffff)?;
                a.mov(ecx, 13)?;
                a.xor(edx, edx)?;
                a.div(ecx)?;
                a.pop(ecx)?;
                a.ret()
            }],
        ),
        // Uses the x87.
        case(
            "regs_callee_uses_x87",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.push(edx)?;
                a.fild(dword_ptr(esp))?;
                a.fmul(real(0))?;
                a.fstp(qword_ptr(edi + 8))?;
                a.pop(eax)?;
                a.add(eax, dword_ptr(edi + 12))?;
                a.ret()
            }],
        ),
        // rep stos, with its registers used afterwards.
        case(
            "regs_callee_fills",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.push(edi)?;
                a.push(ecx)?;
                a.add(edi, 0x10)?;
                a.mov(eax, edx)?;
                a.mov(ecx, 5)?;
                a.rep().stosd()?;
                a.lea(eax, dword_ptr(eax + edi))?;
                a.pop(ecx)?;
                a.pop(edi)?;
                a.ret()
            }],
        ),
        // An operation the back end calls the runtime for: xchg with memory, locked add.
        case(
            "regs_callee_locks",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.mov(eax, edx)?;
                a.xchg(dword_ptr(edi + 0x10), eax)?;
                a.lock().add(dword_ptr(edi + 0x14), edx)?;
                a.ret()
            }],
        ),
        // Writes only memory: no register to return.
        case(
            "regs_no_register_result",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(edx, 0x77)?;
                    a.call(e.at[1] as u64)?;
                    a.call(e.at[1] as u64)?;
                    a.add(edx, ecx)?;
                    a.mov(dword_ptr(edi + 4), edx)?;
                    a.ret()
                },
                |a, _| {
                    a.add(dword_ptr(edi), edx)?;
                    a.mov(dword_ptr(edi + ecx * 4 + 8), edx)?;
                    a.ret()
                },
            ],
        ),
        // Takes values in six registers.
        case(
            "regs_six_inputs",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.push(ebp)?;
                    a.mov(ebp, 5)?;
                    a.call(e.at[1] as u64)?;
                    a.pop(ebp)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, _| {
                    a.lea(eax, dword_ptr(ecx + edx * 2))?;
                    a.add(eax, ebx)?;
                    a.xor(eax, ebp)?;
                    a.add(eax, dword_ptr(esi + 4))?;
                    a.sub(eax, dword_ptr(edi + 4))?;
                    a.ret()
                },
            ],
        ),
        // A frame aligned with `and esp`, put back through ebp.
        case(
            "regs_aligned_frame",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.and(esp, -16)?;
                a.sub(esp, 16)?;
                a.mov(dword_ptr(esp + 4), edx)?;
                a.mov(dword_ptr(esp + 8), ecx)?;
                a.mov(eax, dword_ptr(esp + 4))?;
                a.sub(eax, dword_ptr(esp + 8))?;
                a.mov(esp, ebp)?;
                a.pop(ebp)?;
                a.ret()
            }],
        ),
        // Leaves by a jump to another function.
        Case {
            jumps: &[1],
            ..case(
                "regs_tail_jump",
                &[(0, 0), (1, 0)],
                &[
                    calls_in_a_loop,
                    |a, e| {
                        let mut other = a.create_label();
                        a.test(edx, 1)?;
                        a.jnz(other)?;
                        a.jmp(e.at[2] as u64)?;
                        a.set_label(&mut other)?;
                        a.mov(eax, 9)?;
                        a.ret()
                    },
                    |a, _| {
                        a.mov(eax, edx)?;
                        a.sar(eax, 1)?;
                        a.ret()
                    },
                ],
            )
        },
        // Clears one argument on one path and two on the other: the caller knows which.
        case(
            "regs_paths_clear_different_arguments",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    let mut one = a.create_label();
                    a.and(ecx, 1)?;
                    a.push(int(0))?;
                    a.push(int(1))?;
                    a.call(e.at[1] as u64)?;
                    a.test(ecx, ecx)?;
                    a.jnz(one)?;
                    a.pop(edx)?;
                    a.set_label(&mut one)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.mov(dword_ptr(edi + 4), edx)?;
                    a.ret()
                },
                |a, _| {
                    let mut one = a.create_label();
                    a.mov(eax, dword_ptr(esp + 4))?;
                    a.test(ecx, ecx)?;
                    a.jz(one)?;
                    a.add(eax, dword_ptr(esp + 8))?;
                    a.ret_1(8)?;
                    a.set_label(&mut one)?;
                    a.ret_1(4)
                },
            ],
        ),
        // More blocks than the summary follows.
        case(
            "regs_many_blocks",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.mov(eax, edx)?;
                for n in 0..34 {
                    let mut skip = a.create_label();
                    a.shr(edx, 1)?;
                    a.jnc(skip)?;
                    a.add(eax, n)?;
                    a.set_label(&mut skip)?;
                }
                a.ret()
            }],
        ),
        // Straight code too long to copy into its callers, no calls.
        case(
            "regs_long_leaf",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.mov(eax, edx)?;
                for n in 0..60 {
                    a.add(eax, 0x11 + n)?;
                    a.rol(eax, 3)?;
                }
                a.ret()
            }],
        ),
        // Works on mmx registers.
        case(
            "regs_callee_uses_mmx",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                a.movd(mm0, edx)?;
                a.paddd(mm0, mm0)?;
                a.movd(eax, mm0)?;
                a.emms()?;
                a.ret()
            }],
        ),
        // The result is a flag (assembly helpers return errors in the carry).
        Case {
            flags: true,
            ..case(
                "regs_result_in_the_carry",
                &[(0, 0), (1, 0)],
                &[
                    |a, e| {
                        a.mov(eax, int(4))?;
                        a.call(e.at[1] as u64)?;
                        a.sbb(eax, eax)?;
                        a.mov(dword_ptr(edi), eax)?;
                        a.ret()
                    },
                    |a, _| {
                        a.cmp(eax, int(5))?;
                        a.ret()
                    },
                ],
            )
        },
    ]
}

/// Calls that move the stack in ways a caller has to be told of, or that end elsewhere.
fn stack() -> Vec<Case> {
    vec![
        // Through a pointer, to a function that clears its arguments.
        case(
            "esp_pointer_call_clears_arguments",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.mov(eax, e.at[1])?;
                    a.push(int(0))?;
                    a.push(int(1))?;
                    a.call(eax)?;
                    a.push(eax)?;
                    a.mov(ecx, dword_ptr(esp))?;
                    a.pop(edx)?;
                    a.mov(dword_ptr(edi), ecx)?;
                    a.ret()
                },
                |a, _| {
                    a.mov(eax, dword_ptr(esp + 4))?;
                    a.sub(eax, dword_ptr(esp + 8))?;
                    a.ret_1(8)
                },
            ],
        ),
        // Two functions behind one pointer, clearing different numbers of arguments; the
        // caller puts ESP back itself.
        case(
            "esp_pointer_call_to_either",
            &[(0, 0)],
            &[
                |a, e| {
                    let mut first = a.create_label();
                    a.push(ebp)?;
                    a.mov(ebp, esp)?;
                    a.mov(eax, e.at[1])?;
                    a.test(ecx, 1)?;
                    a.jz(first)?;
                    a.mov(eax, e.at[2])?;
                    a.set_label(&mut first)?;
                    a.push(int(2))?;
                    a.call(eax)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.mov(esp, ebp)?;
                    a.pop(ebp)?;
                    a.ret()
                },
                |a, _| {
                    a.mov(eax, dword_ptr(esp + 4))?;
                    a.ret()
                },
                |a, _| {
                    a.mov(eax, dword_ptr(esp + 4))?;
                    a.not(eax)?;
                    a.ret_1(4)
                },
            ],
        ),
        // ESP kept in memory, and loaded back.
        case(
            "esp_from_memory",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.call(e.at[1] as u64)?;
                    a.mov(edx, esp)?;
                    a.sub(edx, dword_ptr(edi + 0x40))?;
                    a.mov(dword_ptr(edi + 0x40), edx)?;
                    a.ret()
                },
                |a, _| {
                    a.mov(dword_ptr(edi + 0x40), esp)?;
                    a.push(int(0))?;
                    a.push(int(1))?;
                    a.pop(eax)?;
                    a.mov(esp, dword_ptr(edi + 0x40))?;
                    a.ret()
                },
            ],
        ),
        // A frame of a size only known at run time (alloca).
        case(
            "esp_frame_of_any_size",
            &[(0, 0), (1, 0)],
            &[calls_in_a_loop, |a, _| {
                let mut fill = a.create_label();
                a.push(ebp)?;
                a.mov(ebp, esp)?;
                a.push(ecx)?;
                a.mov(ecx, edx)?;
                a.and(ecx, 7)?;
                a.inc(ecx)?;
                a.lea(eax, dword_ptr(ecx * 4))?;
                a.sub(esp, eax)?;
                a.xor(eax, eax)?;
                a.set_label(&mut fill)?;
                a.mov(dword_ptr(esp + ecx * 4 - 4), ecx)?;
                a.add(eax, dword_ptr(esp + ecx * 4 - 4))?;
                a.dec(ecx)?;
                a.jnz(fill)?;
                a.mov(ecx, dword_ptr(ebp - 4))?;
                a.leave()?;
                a.ret()
            }],
        ),
        // A helper that makes its caller's frame (_chkstk).
        case(
            "esp_moved_by_a_helper",
            &[(0, 0)],
            &[
                |a, e| {
                    a.push(ebp)?;
                    a.mov(ebp, esp)?;
                    a.mov(eax, 0x20)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(edx, int(3))?;
                    a.mov(dword_ptr(esp), edx)?;
                    a.mov(dword_ptr(ebp - 4), edx)?;
                    a.mov(eax, dword_ptr(esp))?;
                    a.add(eax, dword_ptr(ebp - 4))?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.leave()?;
                    a.ret()
                },
                |a, _| {
                    a.push(ecx)?;
                    a.lea(ecx, dword_ptr(esp + 8))?;
                    a.sub(ecx, eax)?;
                    a.mov(eax, dword_ptr(esp))?;
                    a.mov(edx, dword_ptr(esp + 4))?;
                    a.mov(esp, ecx)?;
                    a.mov(ecx, eax)?;
                    a.push(edx)?;
                    a.ret()
                },
            ],
        ),
        // The return address goes to a register and back (__SEH_prolog's way out).
        case(
            "esp_return_address_popped",
            &[],
            &[
                |a, e| {
                    a.push(int(2))?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.mov(dword_ptr(edi + 4), esp)?;
                    a.ret()
                },
                |a, _| {
                    a.pop(ecx)?;
                    a.pop(eax)?;
                    a.jmp(ecx)
                },
            ],
        ),
        // `push f; ret` as a jump.
        case(
            "ret_to_a_pushed_address",
            &[],
            &[
                |a, e| {
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    a.mov(eax, int(1))?;
                    a.push(e.at[2])?;
                    a.ret()
                },
                |a, _| {
                    a.neg(eax)?;
                    a.ret()
                },
            ],
        ),
        // A callee of a callee returns past its caller.
        case(
            "ret_past_the_caller",
            &[],
            &[
                |a, e| {
                    a.mov(eax, int(6))?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, e| {
                    a.call(e.at[2] as u64)?;
                    a.add(eax, 1000)?;
                    a.ret()
                },
                |a, _| {
                    let mut on = a.create_label();
                    a.test(eax, 1)?;
                    a.jz(on)?;
                    a.add(esp, 4)?;
                    a.set_label(&mut on)?;
                    a.ret()
                },
            ],
        ),
        // Reads its own return address, and the caller's code after the call.
        case(
            "ret_address_read",
            &[(0, 0)],
            &[
                |a, e| {
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), eax)?;
                    a.ret()
                },
                |a, _| {
                    a.mov(ecx, dword_ptr(esp))?;
                    a.movzx(eax, byte_ptr(ecx))?;
                    a.ret()
                },
            ],
        ),
        // Changes the registers a compiler keeps over calls.
        case(
            "regs_callee_saved_changed",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.push(ebx)?;
                    a.push(ebp)?;
                    a.mov(ebx, 1)?;
                    a.mov(ebp, 2)?;
                    a.call(e.at[1] as u64)?;
                    a.mov(dword_ptr(edi), ebx)?;
                    a.mov(dword_ptr(edi + 4), ebp)?;
                    a.pop(ebp)?;
                    a.pop(ebx)?;
                    a.ret()
                },
                |a, _| {
                    a.add(ebx, int(1))?;
                    a.xor(ebp, int(2))?;
                    a.ret()
                },
            ],
        ),
        // Writes its caller's arguments, which the caller reads again.
        case(
            "args_written_by_the_callee",
            &[(0, 0), (1, 0)],
            &[
                |a, e| {
                    a.push(int(0))?;
                    a.push(int(1))?;
                    a.call(e.at[1] as u64)?;
                    a.pop(ecx)?;
                    a.pop(edx)?;
                    a.mov(dword_ptr(edi), ecx)?;
                    a.mov(dword_ptr(edi + 4), edx)?;
                    a.ret()
                },
                |a, _| {
                    a.inc(dword_ptr(esp + 4))?;
                    a.shl(dword_ptr(esp + 8), 1)?;
                    a.ret()
                },
            ],
        ),
    ]
}
