//! D4: translate `lea r16, m` (16-bit destination, 32-bit effective address) in `front.rs`.
//! Intel SDM Vol. 2A LEA (OperandSize = 16, AddressSize = 32): compute 32-bit effective address
//! offset (ignoring segment prefixes), store low 16 bits in `r16`, and preserve the upper 16
//! bits of the enclosing 32-bit register.

use iced_x86::code_asm::*;

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{Hooks, Out, b, check_ir, fun};
use crate::{front, ir, llvm};

#[test]
fn lea_r16_forms_and_executes() {
    let cases = vec![
        fun(
            "lea_ax_sib_disp",
            b(|a| {
                a.lea(ax, ptr(ecx + edx * 4 + 0x12345))?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "lea_bx_ignores_fs",
            b(|a| {
                a.lea(bx, ptr(ecx + 0x2004).fs())?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "lea_dx_wrap16",
            b(|a| {
                a.lea(dx, ptr(ecx + edx + 0xffff))?;
                a.ret()
            }),
            vec![],
        ),
    ];

    // Verify zero fallbacks and valid IR/LLVM for every case.
    for f in &cases {
        let mut a = CodeAssembler::new(32).unwrap();
        (f.body)(&mut a).unwrap();
        let bytes = a.assemble(0x1000).unwrap();
        let blocks = tc_blocks(&[(0x1000, &bytes)]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let tf = front::tcfn::form(0x1000, &refs).expect("lea r16 must form");
        let (r, st) = front::tcfn::lower(&tf);
        assert_eq!(st.fallbacks, 0, "{}", f.name);
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
    }

    let inputs: [(u32, u32, u32); 4] = [
        (0xdead_beef, 0x0001_0010, 0x0000_0005),
        (0x1234_5678, 0xffff_fff0, 0x0000_0020),
        (0xabcd_0000, 0x0000_0000, 0x0000_0000),
        (0x55aa_ff01, 0x8000_7fff, 0x4000_0003),
    ];

    check_ir(
        "lea_r16_forms_and_executes",
        cases,
        inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (init_dst, ecx_v, edx_v) = inputs[k];
                ctx.cpu.regs.eax = init_dst;
                ctx.cpu.regs.ebx = init_dst;
                ctx.cpu.regs.ecx = ecx_v;
                ctx.cpu.regs.edx = edx_v;
                ctx.cpu.regs.fs_base = 0x0040_0000;
            },
            oracle: &|name, k, c: &Out, _| {
                let (init_dst, ecx_v, edx_v) = inputs[k];
                match name {
                    "lea_ax_sib_disp" => {
                        let ea = ecx_v
                            .wrapping_add(edx_v.wrapping_mul(4))
                            .wrapping_add(0x12345);
                        let want = (init_dst & 0xffff_0000) | (ea & 0xffff);
                        if c.regs[0] != want {
                            return vec![format!(
                                "lea_ax k={k}: eax={:#x}, want {want:#x}",
                                c.regs[0]
                            )];
                        }
                    }
                    "lea_bx_ignores_fs" => {
                        let ea = ecx_v.wrapping_add(0x2004);
                        let want = (init_dst & 0xffff_0000) | (ea & 0xffff);
                        if c.regs[3] != want {
                            return vec![format!(
                                "lea_bx k={k}: ebx={:#x}, want {want:#x}",
                                c.regs[3]
                            )];
                        }
                    }
                    "lea_dx_wrap16" => {
                        let ea = ecx_v.wrapping_add(edx_v).wrapping_add(0xffff);
                        let want = (edx_v & 0xffff_0000) | (ea & 0xffff);
                        if c.regs[2] != want {
                            return vec![format!(
                                "lea_dx k={k}: edx={:#x}, want {want:#x}",
                                c.regs[2]
                            )];
                        }
                    }
                    _ => {}
                }
                Vec::new()
            },
        },
        |_| {},
    );
}
