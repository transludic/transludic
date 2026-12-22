//! Verify the optimized loop and its recovery edges against the interpreter.

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Hooks, check_ir, fun};
use iced_x86::code_asm::*;

#[test]
fn counted_loop_displacements() {
    let (name, code) = case("the third trip can wrap a displaced address", |a| {
        let mut again = a.create_label();
        a.fld1()?;
        a.mov(ecx, 3)?;
        a.lea(edx, ptr(eax + 0x10000))?;
        a.set_label(&mut again)?;
        for j in 0..5u32 {
            a.fadd(qword_ptr(eax + 0x10000 + 8 * j))?;
            a.fadd(qword_ptr(edx + 8 * j))?;
        }
        a.fst(qword_ptr(edi))?;
        a.add(edi, 8)?;
        a.sub(eax, 0xa000)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    check_ir(
        "counted_loop_displacements",
        vec![fun(&name, code, vec![])],
        3,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                let start = [DATA, 0x14000, 0x12000][k];
                ctx.cpu.regs.eax = start;
                for i in 0..3 {
                    for j in 0..5 {
                        ctx.memory
                            .write::<f64>(start + 0x10000 - i * 0xa000 + j * 8, (i + j) as f64);
                    }
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("mul i64 %range"));
            assert!(hot.contains("_base0, i64 65544"));
            assert!(!hot.contains("_base0fits"));
        },
    );
}

#[test]
fn counted_loop_unsigned_division() {
    use crate::tests_tcexec_fns::{CODE, SPAN};
    let (name, code) = case("nonfaulting constant division inside an x87 loop", |a| {
        let mut again = a.create_label();
        a.mov(ebx, 3)?;
        a.set_label(&mut again)?;
        a.xor(edx, edx)?;
        a.mov(ecx, 11)?;
        a.div(ecx)?;
        a.mov(dword_ptr(esi), edx)?;
        a.fild(dword_ptr(esi))?;
        a.fstp(qword_ptr(edi))?;
        a.add(edi, 8)?;
        a.dec(ebx)?;
        a.jnz(again)?;
        a.call((CODE + SPAN) as u64)?;
        a.ret()
    });
    let callee = case("read the final remainder", |a| {
        a.mov(ebx, edx)?;
        a.ret()
    })
    .1;
    check_ir(
        "counted_loop_unsigned_division",
        vec![fun(&name, code, vec![callee])],
        16,
        &Hooks::none(),
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("urem i64"));
            assert!(!ll.contains("call i32 @tcir_divide_error"));
            assert!(hot.contains("%valid_top = icmp eq"));
            assert!(!hot.contains("call void @x87_slow_"));
        },
    );
}

#[test]
fn unsigned_division_quotient_boundary() {
    let (name, code) = case("high word below divisor, then equal", |a| {
        a.mov(edx, 10)?;
        a.mov(ecx, 11)?;
        a.div(ecx)?;
        a.mov(dword_ptr(edi), eax)?;
        a.mov(edx, 11)?;
        a.div(ecx)?;
        a.ret()
    });
    check_ir(
        "unsigned_division_quotient_boundary",
        vec![fun(&name, code, vec![])],
        16,
        &Hooks::none(),
        false,
        |ll| {
            assert_eq!(ll.matches("call i32 @tcir_divide_error").count(), 1);
        },
    );
}
