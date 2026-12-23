//! A counted loop with two copies (llvm_ranges.rs) whose body also moves 8 and 16 bytes at a
//! time: the copy parallel guests take keeps those accesses volatile too.

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Hooks, check_ir, fun};
use crate::tests_tcexec_parallel::copies;
use iced_x86::code_asm::*;

#[test]
fn packed_accesses_in_a_two_copy_loop() {
    // The x87 part is counted_loop_memory_overlap's ascending one. edi is the data window's
    // second half, past edx's last store.
    let (name, code) = case("packed moves after the x87 stores", |a| {
        let mut again = a.create_label();
        a.lea(edx, ptr(eax + 68))?;
        a.mov(ecx, 3)?;
        a.set_label(&mut again)?;
        a.fld(qword_ptr(eax))?;
        a.fadd(qword_ptr(eax + 8))?;
        a.fst(qword_ptr(edx))?;
        a.fadd(qword_ptr(eax))?;
        for j in 1..=3u32 {
            a.fadd(qword_ptr(eax + 8 * j))?;
            a.fst(qword_ptr(edx + 8 * j))?;
        }
        a.fstp(qword_ptr(edx + 32))?;
        a.movsd_2(xmm0, qword_ptr(eax + 8))?;
        a.movsd_2(qword_ptr(edi), xmm0)?;
        a.movups(xmm1, xmmword_ptr(eax))?;
        a.movups(xmmword_ptr(edi + 16), xmm1)?;
        a.add(edx, 32)?;
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    check_ir(
        "packed_accesses_in_a_two_copy_loop",
        vec![fun(&name, code, vec![])],
        8,
        &Hooks {
            prep: &|k, ctx| {
                ctx.cpu.fpu.st_top = 8;
                ctx.cpu.fpu.control = 0x027f;
                ctx.cpu.regs.eax = DATA;
                for i in 0..4 {
                    ctx.memory
                        .write::<f64>(DATA + 8 * i, (k as u32 + i + 1) as f64);
                }
            },
            ..Hooks::none()
        },
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            // `copies` requires every guest access of the parallel copy to be volatile.
            assert_eq!(copies(hot, "range"), 1, "{hot}");
            for access in [
                "load volatile <2 x i32>",
                "load volatile <4 x i32>",
                "store volatile <4 x i32>",
            ] {
                assert!(hot.contains(access), "{access}\n{hot}");
            }
        },
    );
}
