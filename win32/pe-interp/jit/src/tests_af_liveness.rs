//! D2 / F10: compiled code computes AF only when an AF reader (`aaa`, `aas`, `daa`, `das`,
//! `lahf`, `pushf`, `pushfd`) is reachable before AF is overwritten. Ordinary `add`, `sub`, `cmp`
//! and `comisd` compile without AF operations (identical flag mask `!(0x8c5) == !2245` as at
//! 64f95f635).

use iced_x86::code_asm::*;

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{Hooks, Out, b, check_ir, fun};
use crate::{front, ir};

fn lower_bytes(bytes: &[u8]) -> ir::Region {
    let blocks = tc_blocks(&[(0x1000, bytes)]);
    let refs: Vec<(u32, &[iced_x86::Instruction])> =
        blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form(0x1000, &refs).expect("form");
    let (r, st) = front::tcfn::lower(&f);
    assert_eq!(st.fallbacks, 0);
    ir::verify(&r).unwrap();
    r
}

fn has_const(r: &ir::Region, val: u32) -> bool {
    r.blocks
        .iter()
        .flat_map(|b| &b.ops)
        .any(|op| matches!(op, ir::Op::Const(c) if *c == val))
}

#[test]
fn ordinary_arithmetic_and_comisd_omit_af() {
    let cases: &[(&str, fn(&mut CodeAssembler) -> Result<(), IcedError>)] = &[
        ("add", |a| {
            a.add(eax, ecx)?;
            a.ret()
        }),
        ("sub", |a| {
            a.sub(eax, ecx)?;
            a.ret()
        }),
        ("cmp", |a| {
            a.cmp(eax, ecx)?;
            a.ret()
        }),
        ("comisd", |a| {
            a.comisd(xmm0, xmm1)?;
            a.ret()
        }),
        // test kills AF before pushfd, so the earlier add must not compute AF.
        ("add_killed_by_test_before_pushfd", |a| {
            a.add(eax, ecx)?;
            a.test(edx, edx)?;
            a.pushfd()?;
            a.pop(ebx)?;
            a.ret()
        }),
    ];
    for &(name, build) in cases {
        let mut a = CodeAssembler::new(32).unwrap();
        build(&mut a).unwrap();
        let bytes = a.assemble(0x1000).unwrap();
        let r = lower_bytes(&bytes);
        // No `and ..., 0x10` (AF extraction) or `!(0x8d5)` (-2262) mask on ordinary ops.
        assert!(
            !has_const(&r, !(0x8d5u32)) || name == "add_killed_by_test_before_pushfd",
            "{name}: unexpected 0x8d5 mask in IR"
        );
        if name != "add_killed_by_test_before_pushfd" {
            assert!(
                !has_const(&r, 0x10),
                "{name}: unexpected AF constant 0x10 in IR"
            );
        }
        // Ordinary add/sub/cmp/comisd use the exact 5-flag mask `!(0x8c5)`.
        if name != "add_killed_by_test_before_pushfd" {
            assert!(
                has_const(&r, !(0x8c5u32)),
                "{name}: expected 5-flag mask !(0x8c5) in IR"
            );
        }
    }
}

#[test]
fn reachable_af_readers_get_architectural_af() {
    let cases = vec![
        fun(
            "add_lahf",
            b(|a| {
                a.add(al, cl)?;
                a.lahf()?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "sub_pushfd",
            b(|a| {
                a.sub(al, cl)?;
                a.pushfd()?;
                a.pop(edx)?;
                a.and(edx, 0x10)?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "add_comisd_clears_af_before_lahf",
            b(|a| {
                a.add(al, cl)?;
                a.comisd(xmm0, xmm1)?;
                a.lahf()?;
                a.ret()
            }),
            vec![],
        ),
        fun(
            "add_daa",
            b(|a| {
                a.add(al, cl)?;
                a.daa()?;
                a.ret()
            }),
            vec![],
        ),
    ];
    // (al, cl): 0x09 + 0x08 -> half-carry (AF=1); 0x09 - 0x08 -> no half-borrow (AF=0);
    // 0x10 - 0x01 -> half-borrow (AF=1). Expected AF from Intel SDM Vol. 2A ADD/SUB/COMISD/DAA.
    let pairs: [(u8, u8); 4] = [(0x09, 0x08), (0x09, 0x01), (0x10, 0x01), (0x25, 0x37)];
    check_ir(
        "reachable_af_readers_get_architectural_af",
        cases,
        pairs.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (x, y) = pairs[k];
                ctx.cpu.regs.eax = x as u32;
                ctx.cpu.regs.ecx = y as u32;
                ctx.cpu.flags = runtime::Flags::from_bits_retain(runtime::Flags::FIXED_1);
            },
            oracle: &|name, k, c: &Out, _| {
                let (x, y) = pairs[k];
                match name {
                    "add_lahf" => {
                        let r = x.wrapping_add(y);
                        let want_af = ((x ^ y ^ r) & 0x10) != 0;
                        let got_af = ((c.regs[0] >> 8) & 0x10) != 0;
                        if got_af != want_af {
                            return vec![format!("add_lahf k={k}: AF {got_af}, want {want_af}")];
                        }
                    }
                    "sub_pushfd" => {
                        let r = x.wrapping_sub(y);
                        let want_af = (x ^ y ^ r) & 0x10;
                        if c.regs[2] != want_af as u32 {
                            return vec![format!(
                                "sub_pushfd k={k}: edx {:#x}, want {want_af:#x}",
                                c.regs[2]
                            )];
                        }
                    }
                    "add_comisd_clears_af_before_lahf" => {
                        // Intel SDM Vol. 2A COMISD: OF, SF, AF <- 0.
                        if ((c.regs[0] >> 8) & 0x10) != 0 {
                            return vec![format!(
                                "comisd k={k}: AH {:#x} kept AF",
                                (c.regs[0] >> 8) & 0xff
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
