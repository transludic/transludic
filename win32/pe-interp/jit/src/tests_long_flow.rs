//! The long-mode pipeline's cases written by hand, against the host processor
//! (tests_long_hw.rs): what tests_long_gen.rs's one-instruction instances can't cover. The
//! stack, calls and returns, branches on every condition, indirect jumps, the divisions
//! (arranged so that none can fault), bit strings, the string instructions with every
//! repeat prefix in both directions, addressing forms, MXCSR, and some longer sequences of
//! the kinds compilers emit.

#![cfg(all(target_arch = "x86_64", target_os = "linux"))]

use crate::tests_long_hw::{Case, case, check};
use iced_x86::IcedError;
use iced_x86::code_asm::*;

type A = CodeAssembler;
type R = Result<(), IcedError>;

fn stack() -> Vec<Case> {
    vec![
        case("push and pop registers", |a, _| {
            a.push(rax)?;
            a.push(r9)?;
            a.push(rbp)?;
            a.pop(rcx)?;
            a.pop(r10)?;
            a.pop(rdx)?;
            a.ret()
        }),
        case("push immediates", |a, _| {
            a.push(0x7f)?;
            a.push(-2)?;
            a.push(0x1234_5678)?;
            a.push(-0x1234_5678)?;
            a.pop(rax)?;
            a.pop(rcx)?;
            a.pop(rdx)?;
            a.pop(r8)?;
            a.ret()
        }),
        case("push and pop memory", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.push(qword_ptr(rsi))?;
            a.push(qword_ptr(rsi + 8))?;
            a.pop(qword_ptr(rsi + 0x20))?;
            a.pop(qword_ptr(rsi + 0x28))?;
            a.ret()
        }),
        // push rsp pushes the value before the push.
        case("push rsp", |a, _| {
            a.push(rsp)?;
            a.pop(rcx)?;
            a.ret()
        }),
        // pop rsp: the popped value, not incremented.
        case("pop rsp", |a, _| {
            a.mov(rax, rsp)?;
            a.push(rax)?;
            a.pop(rsp)?;
            a.ret()
        }),
        // pop to memory addressed through rsp: the address uses rsp after the pop.
        case("pop [rsp]", |a, _| {
            a.push(rdx)?;
            a.push(rcx)?;
            a.pop(qword_ptr(rsp))?;
            a.pop(r8)?;
            a.ret()
        }),
        // push of memory addressed through rsp: the address uses rsp before the push.
        case("push [rsp]", |a, _| {
            a.push(rdx)?;
            a.push(qword_ptr(rsp))?;
            a.pop(r8)?;
            a.pop(r9)?;
            a.ret()
        }),
        case("frame with leave", |a, _| {
            a.push(rbp)?;
            a.mov(rbp, rsp)?;
            a.sub(rsp, 0x40)?;
            a.mov(qword_ptr(rbp - 8), rdx)?;
            a.mov(dword_ptr(rbp - 0x10), r9d)?;
            a.mov(rcx, qword_ptr(rbp - 8))?;
            a.movsxd(r10, dword_ptr(rbp - 0x10))?;
            a.leave()?;
            a.ret()
        }),
        case("locals below rsp", |a, _| {
            a.sub(rsp, 0x28)?;
            a.mov(qword_ptr(rsp + 0x20), r9)?;
            a.mov(byte_ptr(rsp + 0x1f), cl)?;
            a.mov(word_ptr(rsp + 0x10), dx)?;
            a.movzx(eax, byte_ptr(rsp + 0x20))?;
            a.add(rax, qword_ptr(rsp + 0x20))?;
            a.add(rsp, 0x28)?;
            a.ret()
        }),
        case("xmm spills", |a, _| {
            a.sub(rsp, 0x40)?;
            a.movaps(xmmword_ptr(rsp), xmm6)?;
            a.movups(xmmword_ptr(rsp + 0x11), xmm7)?;
            a.movdqa(xmmword_ptr(rsp + 0x30), xmm12)?;
            a.movaps(xmm1, xmmword_ptr(rsp))?;
            a.movdqu(xmm9, xmmword_ptr(rsp + 0x11))?;
            a.movdqa(xmm2, xmmword_ptr(rsp + 0x30))?;
            a.add(rsp, 0x40)?;
            a.ret()
        }),
    ]
}

fn calls() -> Vec<Case> {
    vec![
        case("call and ret", |a, _| {
            let mut f = a.create_label();
            a.call(f)?;
            a.add(rax, 1)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.add(rax, rcx)?;
            a.ret()
        }),
        case("nested calls", |a, _| {
            let (mut f, mut g) = (a.create_label(), a.create_label());
            a.call(f)?;
            a.xor(rax, rdx)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.push(rbx)?;
            a.mov(rbx, rcx)?;
            a.call(g)?;
            a.add(rax, rbx)?;
            a.pop(rbx)?;
            a.ret()?;
            a.set_label(&mut g)?;
            a.lea(rax, qword_ptr(rax + rax * 2 + 7))?;
            a.ret()
        }),
        case("call through a register", |a, _| {
            let mut f = a.create_label();
            a.lea(r10, qword_ptr(f))?;
            a.call(r10)?;
            a.inc(rax)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.sub(rax, r8)?;
            a.ret()
        }),
        // H448 (d): 64-bit indirect tail-jump chain (> 64 steps) bounded by `host_stack_floor`.
        case("indirect jump chain 64-bit", |a, _| {
            let mut step = a.create_label();
            let mut done = a.create_label();
            a.mov(ecx, 120)?;
            a.lea(r10, qword_ptr(step))?;
            a.jmp(r10)?;
            a.set_label(&mut step)?;
            a.test(ecx, ecx)?;
            a.jz(done)?;
            a.dec(ecx)?;
            a.inc(eax)?;
            a.jmp(r10)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
        case("call through memory", |a, l| {
            let mut f = a.create_label();
            a.mov(rsi, l.data + 0x100)?;
            a.lea(rax, qword_ptr(f))?;
            a.mov(qword_ptr(rsi + 0x18), rax)?;
            a.call(qword_ptr(rsi + 0x18))?;
            a.inc(rcx)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.mov(rcx, r9)?;
            a.ret()
        }),
        // The callee pops its two stack arguments.
        case("ret imm16", |a, _| {
            let mut f = a.create_label();
            a.push(rdx)?;
            a.push(rcx)?;
            a.call(f)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.mov(rax, qword_ptr(rsp + 8))?;
            a.add(rax, qword_ptr(rsp + 16))?;
            a.ret_1(16)
        }),
        // The address of the next instruction, by a call to it.
        case("call next and pop", |a, _| {
            let mut next = a.create_label();
            a.call(next)?;
            a.set_label(&mut next)?;
            a.pop(rax)?;
            a.ret()
        }),
        case("recursion", |a, _| {
            let (mut f, mut done) = (a.create_label(), a.create_label());
            a.mov(ecx, r8d)?;
            a.and(ecx, 7)?;
            a.mov(eax, 1)?;
            a.call(f)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.test(ecx, ecx)?;
            a.je(done)?;
            a.lea(eax, dword_ptr(rax + rax * 2 + 1))?;
            a.dec(ecx)?;
            a.call(f)?;
            a.set_label(&mut done)?;
            a.ret()
        }),
        // A callee that returns somewhere else than its caller: to the caller's caller.
        case("a return past the caller", |a, _| {
            let (mut f, mut g) = (a.create_label(), a.create_label());
            a.call(f)?;
            a.add(rax, 2)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.call(g)?;
            a.add(rax, 0x100)?;
            a.ret()?;
            a.set_label(&mut g)?;
            a.add(rsp, 8)?;
            a.mov(rax, rdx)?;
            a.ret()
        }),
    ]
}

/// `setup; jcc L; mov eax, 1; ret; L: mov eax, 2; ret` for every condition.
fn branches() -> Vec<Case> {
    type J = fn(&mut A, CodeLabel) -> R;
    let jcc: [(&str, J); 16] = [
        ("ja", |a, l| a.ja(l)),
        ("jae", |a, l| a.jae(l)),
        ("jb", |a, l| a.jb(l)),
        ("jbe", |a, l| a.jbe(l)),
        ("je", |a, l| a.je(l)),
        ("jg", |a, l| a.jg(l)),
        ("jge", |a, l| a.jge(l)),
        ("jl", |a, l| a.jl(l)),
        ("jle", |a, l| a.jle(l)),
        ("jne", |a, l| a.jne(l)),
        ("jno", |a, l| a.jno(l)),
        ("jnp", |a, l| a.jnp(l)),
        ("jns", |a, l| a.jns(l)),
        ("jo", |a, l| a.jo(l)),
        ("jp", |a, l| a.jp(l)),
        ("js", |a, l| a.js(l)),
    ];
    type S = fn(&mut A) -> R;
    let setups: [(&str, S); 4] = [
        ("cmp r14, r15", |a| a.cmp(r14, r15)),
        ("cmp r14b, r15b", |a| a.cmp(r14b, r15b)),
        ("add r10d, r11d", |a| a.add(r10d, r11d)),
        ("test r8, r9", |a| a.test(r8, r9)),
    ];
    let mut out = Vec::new();
    for (sn, setup) in setups {
        for (jn, j) in jcc {
            out.push(case(format!("{sn}; {jn}"), move |a, _| {
                let mut l = a.create_label();
                setup(a)?;
                j(a, l)?;
                a.mov(eax, 1)?;
                a.ret()?;
                a.set_label(&mut l)?;
                a.mov(eax, 2)?;
                a.ret()
            }));
        }
    }
    out.extend([
        case("jrcxz", |a, _| {
            let mut l = a.create_label();
            a.mov(rcx, r8)?;
            a.and(rcx, 1)?;
            a.jrcxz(l)?;
            a.mov(eax, 1)?;
            a.ret()?;
            a.set_label(&mut l)?;
            a.mov(eax, 2)?;
            a.ret()
        }),
        // rcx's upper half counts: jrcxz, not jecxz.
        case("jrcxz with the upper half set", |a, _| {
            let mut l = a.create_label();
            a.mov(rcx, 0x1_0000_0000u64)?;
            a.jrcxz(l)?;
            a.mov(eax, 1)?;
            a.ret()?;
            a.set_label(&mut l)?;
            a.mov(eax, 2)?;
            a.ret()
        }),
        case("a counted loop", |a, _| {
            let mut l = a.create_label();
            a.mov(ecx, r8d)?;
            a.and(ecx, 0x1f)?;
            a.inc(ecx)?;
            a.xor(eax, eax)?;
            a.set_label(&mut l)?;
            a.add(eax, ecx)?;
            a.rol(rdx, 3)?;
            a.dec(ecx)?;
            a.jne(l)?;
            a.ret()
        }),
        case("jmp forward and back", |a, _| {
            let (mut over, mut back, mut end) =
                (a.create_label(), a.create_label(), a.create_label());
            a.jmp(over)?;
            a.set_label(&mut back)?;
            a.add(rax, 5)?;
            a.jmp(end)?;
            a.set_label(&mut over)?;
            a.add(rax, rax)?;
            a.jmp(back)?;
            a.set_label(&mut end)?;
            a.ret()
        }),
        case("jmp through a register", |a, _| {
            let mut l = a.create_label();
            a.lea(rax, qword_ptr(l))?;
            a.jmp(rax)?;
            a.mov(ecx, 1)?;
            a.ret()?;
            a.set_label(&mut l)?;
            a.mov(ecx, 2)?;
            a.ret()
        }),
        case("a jump table", |a, l| {
            let mut t = [
                a.create_label(),
                a.create_label(),
                a.create_label(),
                a.create_label(),
            ];
            a.mov(rsi, l.data + 0x100)?;
            for (k, t) in t.iter().enumerate() {
                a.lea(rax, qword_ptr(*t))?;
                a.mov(qword_ptr(rsi + 8 * k as i32), rax)?;
            }
            a.mov(rcx, r8)?;
            a.and(ecx, 3)?;
            a.jmp(qword_ptr(rsi + rcx * 8))?;
            for (k, t) in t.iter_mut().enumerate() {
                a.set_label(t)?;
                a.mov(eax, 10 + k as u32)?;
                a.ret()?;
            }
            Ok(())
        }),
        // Flags live across a branch into each side.
        case("flags across a branch", |a, _| {
            let mut l = a.create_label();
            a.sub(rax, rcx)?;
            a.jb(l)?;
            a.adc(rdx, 0)?;
            a.ret()?;
            a.set_label(&mut l)?;
            a.sbb(rdx, rdx)?;
            a.ret()
        }),
        case("setcc and cmov after a compare", |a, _| {
            a.cmp(r8, r9)?;
            a.setl(al)?;
            a.cmovg(rcx, rdx)?;
            a.cmovbe(r10d, r11d)?;
            a.seta(bl)?;
            a.ret()
        }),
    ]);
    out
}

/// The divisions, with operands arranged so that no input can raise a divide error (the
/// error itself: tests_long_edge.rs).
fn division() -> Vec<Case> {
    vec![
        case("div r64", |a, _| {
            a.xor(edx, edx)?;
            a.or(rcx, 1)?;
            a.div(rcx)?;
            a.ret()
        }),
        // A 128-bit dividend whose upper half is the last remainder, so below the divisor.
        case("div r64, wide dividend", |a, _| {
            a.xor(edx, edx)?;
            a.or(rcx, 1)?;
            a.div(rcx)?;
            a.mov(r10, rax)?;
            a.mov(rax, r9)?;
            a.div(rcx)?;
            a.ret()
        }),
        case("div r32", |a, _| {
            a.xor(edx, edx)?;
            a.or(ecx, 1)?;
            a.div(ecx)?;
            a.ret()
        }),
        case("div r32, wide dividend", |a, _| {
            a.xor(edx, edx)?;
            a.or(r8d, 1)?;
            a.div(r8d)?;
            a.mov(eax, r9d)?;
            a.div(r8d)?;
            a.ret()
        }),
        case("div r16", |a, _| {
            a.xor(edx, edx)?;
            a.or(cx, 1)?;
            a.div(cx)?;
            a.ret()
        }),
        case("div r8", |a, _| {
            a.movzx(eax, al)?;
            a.or(cl, 1)?;
            a.div(cl)?;
            a.ret()
        }),
        case("div m64", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.or(byte_ptr(rsi), 1)?;
            a.xor(edx, edx)?;
            a.div(qword_ptr(rsi))?;
            a.ret()
        }),
        // Halved first, so that the quotient of the sign-extended dividend always fits.
        case("idiv r64", |a, _| {
            a.sar(rax, 1)?;
            a.cqo()?;
            a.or(rcx, 1)?;
            a.idiv(rcx)?;
            a.ret()
        }),
        case("idiv r32", |a, _| {
            a.sar(eax, 1)?;
            a.cdq()?;
            a.or(ecx, 1)?;
            a.idiv(ecx)?;
            a.ret()
        }),
        case("idiv r16", |a, _| {
            a.sar(ax, 1)?;
            a.cwd()?;
            a.or(cx, 1)?;
            a.idiv(cx)?;
            a.ret()
        }),
        case("idiv r8", |a, _| {
            a.movsx(ax, r8b)?;
            a.sar(ax, 1)?;
            a.or(cl, 1)?;
            a.idiv(cl)?;
            a.ret()
        }),
        case("idiv m32", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.or(byte_ptr(rsi), 1)?;
            a.sar(eax, 1)?;
            a.cdq()?;
            a.idiv(dword_ptr(rsi))?;
            a.ret()
        }),
        // Wide signed dividends: a divisor of at least 16 and an upper half of at most a
        // quarter of it in magnitude, so the quotient is below 2^62 in magnitude.
        case("idiv r64, wide positive dividend", |a, _| {
            a.shr(rcx, 1)?;
            a.or(rcx, 16)?;
            a.mov(rdx, rcx)?;
            a.sar(rdx, 2)?;
            a.idiv(rcx)?;
            a.ret()
        }),
        case("idiv r64, wide negative dividend", |a, _| {
            a.shr(rcx, 1)?;
            a.or(rcx, 16)?;
            a.mov(rdx, rcx)?;
            a.sar(rdx, 2)?;
            a.neg(rdx)?;
            a.idiv(rcx)?;
            a.ret()
        }),
        case("idiv r64, wide dividend, negative divisor", |a, _| {
            a.shr(rcx, 1)?;
            a.or(rcx, 16)?;
            a.mov(rdx, rcx)?;
            a.sar(rdx, 2)?;
            a.neg(rcx)?;
            a.idiv(rcx)?;
            a.ret()
        }),
        case("idiv r32, wide negative dividend", |a, _| {
            a.shr(ecx, 1)?;
            a.or(ecx, 16)?;
            a.mov(edx, ecx)?;
            a.sar(edx, 2)?;
            a.neg(edx)?;
            a.idiv(ecx)?;
            a.ret()
        }),
    ]
}

/// bt, bts, btr, btc on memory with the bit offset in a register: signed, and reaching the
/// words around the operand.
fn bits() -> Vec<Case> {
    macro_rules! ops {
        ($($op:ident)*) => {{
            let mut out: Vec<Case> = Vec::new();
            $(
                // Offsets of -128..127 bits.
                out.push(case(concat!(stringify!($op), " m64, r64"), |a, l| {
                    a.mov(rsi, l.data + 0x800)?;
                    a.movsx(rcx, r8b)?;
                    a.$op(qword_ptr(rsi), rcx)?;
                    a.ret()
                }));
                out.push(case(concat!(stringify!($op), " m32, r32"), |a, l| {
                    a.mov(rsi, l.data + 0x800)?;
                    a.movsx(ecx, r8b)?;
                    a.$op(dword_ptr(rsi), ecx)?;
                    a.ret()
                }));
                out.push(case(concat!(stringify!($op), " m16, r16"), |a, l| {
                    a.mov(rsi, l.data + 0x800)?;
                    a.movsx(cx, r8b)?;
                    a.$op(word_ptr(rsi), cx)?;
                    a.ret()
                }));
                // Up to 1023 bytes above and below.
                out.push(case(concat!(stringify!($op), " m64, r64 far above"), |a, l| {
                    a.mov(rsi, l.data + 0x800)?;
                    a.mov(rcx, r9)?;
                    a.and(rcx, 0x1fff)?;
                    a.$op(qword_ptr(rsi), rcx)?;
                    a.ret()
                }));
                out.push(case(concat!(stringify!($op), " m32, r32 far below"), |a, l| {
                    a.mov(rsi, l.data + 0x800)?;
                    a.mov(ecx, r9d)?;
                    a.or(ecx, -0x2000)?;
                    a.$op(dword_ptr(rsi), ecx)?;
                    a.ret()
                }));
            )*
            out
        }};
    }
    ops!(bt bts btr btc)
}

fn string_op(a: &mut A, op: u32, size: u32, rep: u32) -> R {
    match rep {
        1 => {
            let _ = a.rep();
        }
        2 => {
            let _ = a.repne();
        }
        _ => {}
    }
    match (op, size) {
        (0, 1) => a.movsb(),
        (0, 2) => a.movsw(),
        (0, 4) => a.movsd(),
        (0, _) => a.movsq(),
        (1, 1) => a.stosb(),
        (1, 2) => a.stosw(),
        (1, 4) => a.stosd(),
        (1, _) => a.stosq(),
        (2, 1) => a.lodsb(),
        (2, 2) => a.lodsw(),
        (2, 4) => a.lodsd(),
        (2, _) => a.lodsq(),
        (3, 1) => a.scasb(),
        (3, 2) => a.scasw(),
        (3, 4) => a.scasd(),
        (3, _) => a.scasq(),
        (_, 1) => a.cmpsb(),
        (_, 2) => a.cmpsw(),
        (_, 4) => a.cmpsd(),
        _ => a.cmpsq(),
    }
}

/// Every string instruction at every size, alone and with each repeat prefix, forward and
/// backward, with a count of 0..63 from the input; then runs whose length is known.
fn strings() -> Vec<Case> {
    const NAMES: [&str; 5] = ["movs", "stos", "lods", "scas", "cmps"];
    let mut out = Vec::new();
    for op in 0..5u32 {
        for size in [1u32, 2, 4, 8] {
            // rep (movs, stos, lods), or repe and repne (scas, cmps).
            for rep in 0..if op >= 3 { 3 } else { 2 } {
                for down in [false, true] {
                    let name = format!(
                        "{}{}{} x{size}",
                        ["", "rep/repe ", "repne "][rep as usize],
                        NAMES[op as usize],
                        if down { " backward" } else { "" }
                    );
                    out.push(case(name, move |a, l| {
                        a.mov(rsi, l.data + if down { 0x400 } else { 0x100 })?;
                        a.mov(rdi, l.data + if down { 0xa00 } else { 0x700 })?;
                        a.mov(rcx, r8)?;
                        a.and(ecx, 0x3f)?;
                        if down {
                            a.std()?;
                        }
                        // The flags the compares start from.
                        a.cmp(r14, r15)?;
                        string_op(a, op, size, rep)?;
                        a.ret()
                    }));
                }
            }
        }
    }
    // A copy, then a compare of the copy: equal to the end, or to a byte changed on the way.
    for poke in [false, true] {
        out.push(case(
            format!(
                "rep movsb then repe cmpsb{}",
                if poke { ", one byte differs" } else { "" }
            ),
            move |a, l| {
                for pass in 0..2 {
                    a.mov(rsi, l.data + 0x100)?;
                    a.mov(rdi, l.data + 0x700)?;
                    a.mov(ecx, 40)?;
                    if pass == 0 {
                        a.rep().movsb()?;
                        if poke {
                            a.xor(byte_ptr(rdi - 23), 0x55)?;
                        }
                    } else {
                        a.repe().cmpsb()?;
                    }
                }
                a.ret()
            },
        ));
    }
    out.extend([
        case("repne scasb finds a byte", |a, l| {
            a.mov(rdi, l.data + 0x700)?;
            a.mov(al, byte_ptr(rdi + 9))?;
            a.mov(ecx, 40)?;
            a.repne().scasb()?;
            a.ret()
        }),
        case("rep stosq then repe scasq", |a, l| {
            a.mov(rdi, l.data + 0x700)?;
            a.mov(ecx, 12)?;
            a.rep().stosq()?;
            a.mov(rdi, l.data + 0x700)?;
            a.mov(ecx, 20)?;
            a.repe().scasq()?;
            a.ret()
        }),
        case("repne cmpsw until equal words", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(rdi, l.data + 0x700)?;
            a.mov(ax, word_ptr(rsi + 14))?;
            a.mov(word_ptr(rdi + 14), ax)?;
            a.mov(ecx, 30)?;
            a.repne().cmpsw()?;
            a.ret()
        }),
        // Overlapping copies: each element is read after earlier ones were written.
        case("rep movsb onto the next byte", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lea(rdi, qword_ptr(rsi + 1))?;
            a.mov(ecx, 30)?;
            a.rep().movsb()?;
            a.ret()
        }),
        case("rep movsq onto the next qword", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lea(rdi, qword_ptr(rsi + 8))?;
            a.mov(ecx, 10)?;
            a.rep().movsq()?;
            a.ret()
        }),
        case("rep movsd three bytes on", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lea(rdi, qword_ptr(rsi + 3))?;
            a.mov(ecx, 17)?;
            a.rep().movsd()?;
            a.ret()
        }),
        case("rep movsb onto the byte before", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lea(rdi, qword_ptr(rsi - 1))?;
            a.mov(ecx, 30)?;
            a.rep().movsb()?;
            a.ret()
        }),
        case("rep movsw backward onto the word after", |a, l| {
            a.mov(rsi, l.data + 0x400)?;
            a.lea(rdi, qword_ptr(rsi + 2))?;
            a.mov(ecx, 25)?;
            a.std()?;
            a.rep().movsw()?;
            a.ret()
        }),
        case("rep movsb backward onto the byte before", |a, l| {
            a.mov(rsi, l.data + 0x400)?;
            a.lea(rdi, qword_ptr(rsi - 1))?;
            a.mov(ecx, 25)?;
            a.std()?;
            a.rep().movsb()?;
            a.ret()
        }),
        // A count of zero does nothing, to the flags too.
        case("rep with a zero count", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(rdi, l.data + 0x700)?;
            a.cmp(r14, r15)?;
            a.xor(ecx, ecx)?;
            a.mov(ecx, 0)?;
            a.cmp(r14, r15)?;
            a.rep().movsb()?;
            a.repe().cmpsb()?;
            a.repne().scasd()?;
            a.rep().stosq()?;
            a.ret()
        }),
        // The whole of rcx counts.
        case("rep stosb with a count over 255", |a, l| {
            a.mov(rdi, l.data + 0x400)?;
            a.mov(ecx, 0x301)?;
            a.rep().stosb()?;
            a.ret()
        }),
    ]);
    out
}

fn addressing() -> Vec<Case> {
    vec![
        case("lea forms", |a, _| {
            a.lea(rax, qword_ptr(r8 + r9 * 8 + 0x1234))?;
            a.lea(ecx, dword_ptr(r8 + r9 * 2 - 5))?;
            a.lea(dx, word_ptr(r10 + r11 + 3))?;
            a.lea(rbx, qword_ptr(r13))?;
            a.lea(rsi, qword_ptr(r12 + r13))?;
            a.lea(rdi, qword_ptr(rbp + rax))?;
            a.lea(r14, qword_ptr(rsp + 8))?;
            a.lea(r15, qword_ptr(r9 * 4 + 0x10))?;
            a.ret()
        }),
        // 32-bit address registers: the sum wraps at 32 bits and is zero-extended.
        case("lea with 32-bit addressing", |a, _| {
            a.lea(rax, qword_ptr(r8d + r9d * 4 + 7))?;
            a.lea(ecx, dword_ptr(r10d + r11d))?;
            a.lea(rdx, qword_ptr(ebx - 1))?;
            a.ret()
        }),
        case("lea rip", |a, _| {
            let mut l = a.create_label();
            a.lea(rax, qword_ptr(l))?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        case("loads and stores with an index", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(rcx, r8)?;
            a.and(ecx, 0x3f)?;
            a.mov(eax, dword_ptr(rsi + rcx * 4))?;
            a.movsxd(rdx, dword_ptr(rsi + rcx * 4 + 4))?;
            a.mov(qword_ptr(rsi + rcx * 8 + 0x200), rdx)?;
            a.movzx(r9d, word_ptr(rsi + rcx * 2 + 1))?;
            a.movsx(r10, byte_ptr(rsi + rcx + 3))?;
            a.mov(byte_ptr(rsi + rcx + 0x300), r10b)?;
            a.mov(word_ptr(rsi + rcx * 2 + 0x380), r9w)?;
            a.add(dword_ptr(rsi + rcx * 4 + 0x400), eax)?;
            a.ret()
        }),
        case("a load with 32-bit addressing that wraps", |a, l| {
            a.mov(rbx, l.data + 0x110)?;
            a.mov(ecx, -8)?;
            a.mov(rax, qword_ptr(ebx + ecx))?;
            a.mov(rdx, qword_ptr(ebx + ecx * 2 + 0x20))?;
            a.ret()
        }),
        case("bases that need a displacement or an index byte", |a, l| {
            a.mov(r13, l.data + 0x100)?;
            a.mov(r12, l.data + 0x180)?;
            a.mov(rbp, l.data + 0x200)?;
            a.mov(rax, qword_ptr(r13))?;
            a.add(rax, qword_ptr(r12))?;
            a.xor(rax, qword_ptr(rbp))?;
            a.mov(qword_ptr(r12 + 8), rax)?;
            a.mov(rcx, qword_ptr(rsp))?;
            a.ret()
        }),
        case("a load and store at an absolute address", |a, l| {
            a.mov(rax, qword_ptr(l.data + 0x100))?;
            a.add(qword_ptr(l.data + 0x108), rax)?;
            a.ret()
        }),
    ]
}

fn misc() -> Vec<Case> {
    vec![
        // Loaded with the default (round to nearest, every exception masked), read back.
        case("ldmxcsr and stmxcsr", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(dword_ptr(rsi), 0x1f80)?;
            a.ldmxcsr(dword_ptr(rsi))?;
            a.stmxcsr(dword_ptr(rsi + 8))?;
            a.ret()
        }),
        case(
            "32-bit writes clear the upper half, 16 and 8 keep it",
            |a, _| {
                a.mov(eax, eax)?;
                a.mov(cx, dx)?;
                a.mov(bl, r9b)?;
                a.mov(dh, bl)?;
                a.xor(r11d, r11d)?;
                a.add(r12w, r13w)?;
                a.cmovne(r14d, r15d)?;
                a.ret()
            },
        ),
    ]
}

/// Exchanges with memory, plain and locked, for each operand size: a compare that fails (the
/// inputs' data) and one that succeeds.
fn atomics() -> Vec<Case> {
    vec![
        case("cmpxchg that fails or succeeds", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.lock().cmpxchg(qword_ptr(rsi), rcx)?;
            a.lock().cmpxchg(qword_ptr(rsi), rcx)?;
            a.mov(rdx, rax)?;
            a.lock().cmpxchg(dword_ptr(rsi + 8), ecx)?;
            a.lock().cmpxchg(dword_ptr(rsi + 8), ecx)?;
            a.mov(r8, rax)?;
            a.lock().cmpxchg(word_ptr(rsi + 16), cx)?;
            a.lock().cmpxchg(word_ptr(rsi + 16), cx)?;
            a.mov(r9, rax)?;
            a.lock().cmpxchg(byte_ptr(rsi + 24), cl)?;
            a.lock().cmpxchg(byte_ptr(rsi + 24), cl)?;
            a.ret()
        }),
        // Its flags are the comparison's.
        case("lock cmpxchg flags", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(rax, r14)?;
            a.mov(qword_ptr(rsi), r15)?;
            a.lock().cmpxchg(qword_ptr(rsi), rcx)?;
            a.ret()
        }),
        // The upper half of rax: kept when the 32-bit comparison succeeds.
        case("lock cmpxchg of 32 bits, equal", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(dword_ptr(rsi), eax)?;
            a.lock().cmpxchg(dword_ptr(rsi), ecx)?;
            a.ret()
        }),
        // Without a lock prefix: unequal, then equal.
        case("cmpxchg of 32 bits with memory", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.mov(r8, rax)?;
            a.not(r8)?;
            a.mov(qword_ptr(rsi), r8)?;
            a.cmpxchg(dword_ptr(rsi), ecx)?;
            a.mov(r9, rax)?;
            a.mov(rax, r8)?;
            a.cmpxchg(dword_ptr(rsi), ecx)?;
            a.ret()
        }),
        // Unequal: r8 keeps all 64 bits, rax loses its upper half.
        case("cmpxchg of 32-bit registers, unequal", |a, _| {
            a.mov(r8, rax)?;
            a.not(r8)?;
            a.cmpxchg(r8d, ecx)?;
            a.ret()
        }),
        // Equal in the low halves only: r8 loses its upper half, rax keeps all 64 bits.
        case("cmpxchg of 32-bit registers, equal", |a, _| {
            a.mov(r8, rax)?;
            a.btc(r8, 40)?;
            a.cmpxchg(r8d, ecx)?;
            a.ret()
        }),
        case("cmpxchg of eax itself", |a, _| {
            a.cmpxchg(eax, ecx)?;
            a.ret()
        }),
        case("cmpxchg with one register twice", |a, _| {
            a.cmpxchg(r8d, r8d)?;
            a.cmpxchg(r9d, eax)?;
            a.ret()
        }),
        case("cmpxchg of 16-bit and 8-bit registers", |a, _| {
            a.cmpxchg(r8w, cx)?;
            a.cmpxchg(r8w, dx)?;
            a.cmpxchg(r9b, cl)?;
            a.cmpxchg(r9b, dl)?;
            a.cmpxchg(bh, cl)?;
            a.ret()
        }),
        // What other instructions do with a 32-bit register they have nothing to put in: bsf,
        // bsr and rep lods leave all of it, the others clear its upper half.
        case("32-bit registers without a new value", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.xor(ecx, ecx)?;
            a.bsf(edx, ecx)?;
            a.bsr(ebx, ecx)?;
            a.rep().lodsd()?;
            a.shl(r8d, cl)?;
            a.shr(r9d, cl)?;
            a.sar(r10d, cl)?;
            a.rol(r11d, cl)?;
            a.ror(r12d, cl)?;
            a.cmp(rcx, rcx)?;
            a.cmovne(r13d, eax)?;
            a.ret()
        }),
        case("xchg with memory", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.xchg(qword_ptr(rsi), rax)?;
            a.lock().xchg(qword_ptr(rsi + 8), rcx)?;
            a.lock().xchg(dword_ptr(rsi + 16), edx)?;
            a.xchg(word_ptr(rsi + 24), bx)?;
            a.xchg(byte_ptr(rsi + 32), dh)?;
            a.ret()
        }),
    ]
}

/// Longer sequences, as compilers emit them.
fn programs() -> Vec<Case> {
    vec![
        case("a 64-bit hash mix", |a, _| {
            a.mov(rax, r8)?;
            a.mov(rcx, 0xff51_afd7_ed55_8ccdu64)?;
            a.mov(rdx, rax)?;
            a.shr(rdx, 33)?;
            a.xor(rax, rdx)?;
            a.imul_2(rax, rcx)?;
            a.rol(rax, 27)?;
            a.mov(rdx, rax)?;
            a.shr(rdx, 29)?;
            a.xor(rax, rdx)?;
            a.not(rax)?;
            a.ret()
        }),
        case("a linear congruential loop", |a, _| {
            let mut l = a.create_label();
            a.mov(ecx, 20)?;
            a.mov(eax, r9d)?;
            a.set_label(&mut l)?;
            a.imul_3(eax, eax, 1_103_515_245)?;
            a.add(eax, 12345)?;
            a.mov(edx, eax)?;
            a.shr(edx, 16)?;
            a.add(r10, rdx)?;
            a.dec(ecx)?;
            a.jne(l)?;
            a.ret()
        }),
        case(
            "signed division by a constant, by multiplication",
            |a, _| {
                a.mov(rax, 0x6666_6666_6666_6667u64)?;
                a.imul(r8)?;
                a.sar(rdx, 2)?;
                a.mov(rax, rdx)?;
                a.shr(rax, 63)?;
                a.add(rdx, rax)?;
                a.ret()
            },
        ),
        case("unsigned 128-bit product", |a, _| {
            a.mov(rax, r8)?;
            a.mul(r9)?;
            a.mov(r10, rax)?;
            a.mov(r11, rdx)?;
            a.ret()
        }),
        case("a byte loop over memory", |a, l| {
            let mut top = a.create_label();
            a.mov(rsi, l.data + 0x100)?;
            a.mov(rdi, l.data + 0x700)?;
            a.mov(ecx, 37)?;
            a.xor(edx, edx)?;
            a.set_label(&mut top)?;
            a.movzx(eax, byte_ptr(rsi))?;
            a.add(edx, eax)?;
            a.xor(al, 0x5a)?;
            a.mov(byte_ptr(rdi), al)?;
            a.inc(rsi)?;
            a.inc(rdi)?;
            a.sub(ecx, 1)?;
            a.jne(top)?;
            a.ret()
        }),
        case("minimum and maximum by cmov", |a, _| {
            a.mov(rax, r8)?;
            a.cmp(r9, rax)?;
            a.cmovl(rax, r9)?;
            a.mov(rcx, r8)?;
            a.cmp(r9, rcx)?;
            a.cmova(rcx, r9)?;
            a.ret()
        }),
        case("a float dot product", |a, l| {
            let mut top = a.create_label();
            a.mov(rsi, l.data + 0x100)?;
            a.mov(ecx, 8)?;
            a.xorps(xmm0, xmm0)?;
            a.set_label(&mut top)?;
            a.movss(xmm1, dword_ptr(rsi))?;
            a.mulss(xmm1, dword_ptr(rsi + 0x40))?;
            a.addss(xmm0, xmm1)?;
            a.add(rsi, 4)?;
            a.dec(ecx)?;
            a.jne(top)?;
            a.cvtss2sd(xmm2, xmm0)?;
            a.movsd_2(qword_ptr(rsi + 0x100), xmm2)?;
            a.ret()
        }),
        case("integers to floats and back", |a, _| {
            a.cvtsi2sd(xmm0, r8)?;
            a.cvtsi2ss(xmm1, r9d)?;
            a.cvtss2sd(xmm1, xmm1)?;
            a.mulsd(xmm0, xmm1)?;
            a.sqrtsd(xmm2, xmm0)?;
            a.cvttsd2si(rax, xmm0)?;
            a.cvtsd2si(ecx, xmm2)?;
            a.ucomisd(xmm0, xmm1)?;
            a.seta(dl)?;
            a.setp(bl)?;
            a.ret()
        }),
        case("a float compare and branch", |a, _| {
            let (mut l, mut nan) = (a.create_label(), a.create_label());
            a.ucomiss(xmm3, xmm4)?;
            a.jp(nan)?;
            a.jb(l)?;
            a.mov(eax, 1)?;
            a.ret()?;
            a.set_label(&mut l)?;
            a.mov(eax, 2)?;
            a.ret()?;
            a.set_label(&mut nan)?;
            a.mov(eax, 3)?;
            a.ret()
        }),
        case("packed integers", |a, l| {
            a.mov(rsi, l.data + 0x100)?;
            a.movdqu(xmm0, xmmword_ptr(rsi + 1))?;
            a.movdqa(xmm1, xmmword_ptr(rsi + 0x20))?;
            a.paddd(xmm0, xmm1)?;
            a.pshufd(xmm2, xmm0, 0x1b)?;
            a.pxor(xmm2, xmm1)?;
            a.psrld(xmm2, 3)?;
            a.punpcklbw(xmm2, xmm0)?;
            a.pmovmskb(eax, xmm2)?;
            a.movd(ecx, xmm2)?;
            a.movq(rdx, xmm0)?;
            a.movdqu(xmmword_ptr(rsi + 0x43), xmm2)?;
            a.ret()
        }),
    ]
}

/// Every case here (tests_long_gen.rs counts their mnemonics as run).
pub(crate) fn all() -> Vec<Case> {
    [
        stack(),
        calls(),
        branches(),
        division(),
        bits(),
        strings(),
        addressing(),
        misc(),
        atomics(),
        programs(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

#[test]
fn stack_cases() {
    check(stack(), "flow-stack");
}

#[test]
fn call_cases() {
    check(calls(), "flow-calls");
}

#[test]
fn branch_cases() {
    check(branches(), "flow-branches");
}

#[test]
fn division_cases() {
    check(division(), "flow-division");
}

#[test]
fn bit_string_cases() {
    check(bits(), "flow-bits");
}

#[test]
fn string_cases() {
    check(strings(), "flow-strings");
}

#[test]
fn addressing_cases() {
    check(addressing(), "flow-addressing");
}

#[test]
fn other_cases() {
    check(misc().into_iter().chain(programs()).collect(), "flow-other");
}

#[test]
fn atomic_cases() {
    check(atomics(), "flow-atomics");
}
