//! D5: translate 16-bit `shld` and `shrd` (`r/m16, r16, imm8|cl`) in `front.rs`.
//! Intel SDM Vol. 2B SHLD/SHRD (16-bit): count is masked to 5 bits; count == 0 leaves
//! destination and flags unchanged; 1..=16 shifts dst left/right filling from src, setting CF
//! to the last bit shifted out, SF/ZF/PF from the 16-bit result, and OF (only for count == 1)
//! if the sign bit changed; 17..=31 matches `shld16`/`shrd16` (32-bit rotate of `(dst<<16)|src`
//! or `(src<<16)|dst`).

use iced_x86::code_asm::*;

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{DATA, Hooks, Out, b, check_ir, fun};
use crate::{front, ir, llvm};

fn model_shld16(x: u16, y: u16, count: u8, flags: u32) -> (u16, u32) {
    let c = count & 31;
    if c == 0 {
        return (x, flags);
    }
    let wide = ((x as u32) << 16) | (y as u32);
    let rot = wide.rotate_left(c as u32);
    let r = (rot >> 16) as u16;
    let cf = rot & 1;
    let pf = (((r as u8).count_ones() % 2) == 0) as u32;
    let zf = (r == 0) as u32;
    let sf = ((r >> 15) & 1) as u32;
    let of = (((x ^ r) >> 15) & 1) as u32;
    let mut mask = 0x00c5u32; // CF(0) | PF(2) | ZF(6) | SF(7)
    if c == 1 {
        mask |= 0x0800; // OF(11)
    }
    let nf = cf | (pf << 2) | (zf << 6) | (sf << 7) | (of << 11);
    (r, (flags & !mask) | (nf & mask))
}

fn model_shrd16(x: u16, y: u16, count: u8, flags: u32) -> (u16, u32) {
    let c = count & 31;
    if c == 0 {
        return (x, flags);
    }
    let wide = ((y as u32) << 16) | (x as u32);
    let rot = wide.rotate_right(c as u32);
    let r = rot as u16;
    let cf = rot >> 31;
    let pf = (((r as u8).count_ones() % 2) == 0) as u32;
    let zf = (r == 0) as u32;
    let sf = ((r >> 15) & 1) as u32;
    let of = (((x ^ r) >> 15) & 1) as u32;
    let mut mask = 0x00c5u32;
    if c == 1 {
        mask |= 0x0800;
    }
    let nf = cf | (pf << 2) | (zf << 6) | (sf << 7) | (of << 11);
    (r, (flags & !mask) | (nf & mask))
}

#[test]
fn shld16_shrd16_forms_and_executes() {
    let mut cases = Vec::new();

    // ClientSdk.dll pattern (`shld di, si, 1`) plus immediate counts covering 0, 1, 4, 15, 16,
    // 17, 20, 31, 32 (masked to 0).
    for n in [0u32, 1, 4, 15, 16, 17, 20, 31, 32] {
        cases.push(fun(
            &format!("shld16_reg_imm_{n}"),
            b(move |a| {
                a.shld(di, si, n)?;
                a.ret()
            }),
            vec![],
        ));
        cases.push(fun(
            &format!("shrd16_reg_imm_{n}"),
            b(move |a| {
                a.shrd(di, si, n)?;
                a.ret()
            }),
            vec![],
        ));
    }

    // CL forms for registers and memory, plus imm8 forms for memory.
    cases.push(fun(
        "shld16_reg_cl",
        b(|a| {
            a.shld(di, si, cl)?;
            a.ret()
        }),
        vec![],
    ));
    cases.push(fun(
        "shrd16_reg_cl",
        b(|a| {
            a.shrd(di, si, cl)?;
            a.ret()
        }),
        vec![],
    ));
    cases.push(fun(
        "shld16_mem_imm_1",
        b(|a| {
            a.shld(word_ptr(eax + 2), bx, 1)?;
            a.ret()
        }),
        vec![],
    ));
    cases.push(fun(
        "shld16_mem_imm_0",
        b(|a| {
            a.shld(word_ptr(eax + 2), bx, 0)?;
            a.ret()
        }),
        vec![],
    ));
    cases.push(fun(
        "shrd16_mem_imm_4",
        b(|a| {
            a.shrd(word_ptr(eax + 2), bx, 4)?;
            a.ret()
        }),
        vec![],
    ));
    cases.push(fun(
        "shld16_mem_cl",
        b(|a| {
            a.shld(word_ptr(eax + 2), bx, cl)?;
            a.ret()
        }),
        vec![],
    ));
    cases.push(fun(
        "shrd16_mem_cl",
        b(|a| {
            a.shrd(word_ptr(eax + 2), bx, cl)?;
            a.ret()
        }),
        vec![],
    ));

    // Verify every case lowers with 0 fallbacks and passes IR + LLVM verification.
    for f in &cases {
        let mut a = CodeAssembler::new(32).unwrap();
        (f.body)(&mut a).unwrap();
        let bytes = a.assemble(0x1000).unwrap();
        let blocks = tc_blocks(&[(0x1000, &bytes)]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let tf = front::tcfn::form(0x1000, &refs).expect("shld16/shrd16 must form");
        let (r, st) = front::tcfn::lower(&tf);
        assert_eq!(st.fallbacks, 0, "{}", f.name);
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
    }

    // (edi, esi, ecx, ebx, init_flags)
    // Includes high-16 preservation values, sign flips, zero result, OF preserved when count != 1,
    // and CL counts 0, 1, 4, 16, 20, 31, 32, 33.
    let inputs: [(u32, u32, u32, u32, u32); 8] = [
        (0xdead_4000, 0xbeef_8000, 0x1111_0001, 0x2222_8000, 0x0002),
        (0x1234_1234, 0x5678_abcd, 0x3333_0004, 0x4444_abcd, 0x08c5),
        (0xaaaa_1235, 0xbbbb_0000, 0x5555_0010, 0x6666_0000, 0x0800),
        (0xcccc_0001, 0xdddd_0001, 0x7777_0000, 0x8888_0001, 0x0845),
        (0x9999_8234, 0x7777_abcd, 0x0000_0020, 0x1111_abcd, 0x0081),
        (0x5555_1234, 0x3333_abcd, 0x2222_0014, 0x9999_abcd, 0x0802),
        (0x7777_8000, 0x8888_0001, 0x4444_001f, 0x5555_0001, 0x0046),
        (0x1357_c000, 0x2468_7fff, 0x6666_0021, 0x7777_7fff, 0x0802),
    ];

    check_ir(
        "shld16_shrd16_forms_and_executes",
        cases,
        inputs.len(),
        &Hooks {
            prep: &|k, ctx| {
                let (edi_v, esi_v, ecx_v, ebx_v, fl) = inputs[k];
                ctx.cpu.regs.edi = edi_v;
                ctx.cpu.regs.esi = esi_v;
                ctx.cpu.regs.ecx = ecx_v;
                ctx.cpu.regs.ebx = ebx_v;
                ctx.cpu.regs.eax = DATA;
                ctx.cpu.flags = runtime::Flags::from_bits_retain(fl);
                // Guard words around DATA + 2 so we verify adjacent bytes are untouched.
                ctx.memory.write::<u16>(DATA, 0xa55a);
                ctx.memory.write::<u16>(DATA + 2, edi_v as u16);
                ctx.memory.write::<u16>(DATA + 4, 0x5aa5);
            },
            oracle: &|name, k, c: &Out, _| {
                let (edi_v, esi_v, ecx_v, ebx_v, fl) = inputs[k];
                let x = edi_v as u16;
                let flag_mask = 0x08c5u32; // OF | SF | ZF | PF | CF
                if let Some(rest) = name.strip_prefix("shld16_reg_imm_") {
                    let n: u8 = rest.parse().unwrap();
                    let (wr, wf) = model_shld16(x, esi_v as u16, n, fl);
                    let want_edi = (edi_v & 0xffff_0000) | wr as u32;
                    if c.regs[5] != want_edi || (c.flags & flag_mask) != (wf & flag_mask) {
                        return vec![format!(
                            "{name} k={k}: edi={:#x} fl={:#x}, want edi={want_edi:#x} fl={:#x}",
                            c.regs[5],
                            c.flags & flag_mask,
                            wf & flag_mask
                        )];
                    }
                } else if let Some(rest) = name.strip_prefix("shrd16_reg_imm_") {
                    let n: u8 = rest.parse().unwrap();
                    let (wr, wf) = model_shrd16(x, esi_v as u16, n, fl);
                    let want_edi = (edi_v & 0xffff_0000) | wr as u32;
                    if c.regs[5] != want_edi || (c.flags & flag_mask) != (wf & flag_mask) {
                        return vec![format!(
                            "{name} k={k}: edi={:#x} fl={:#x}, want edi={want_edi:#x} fl={:#x}",
                            c.regs[5],
                            c.flags & flag_mask,
                            wf & flag_mask
                        )];
                    }
                } else if name == "shld16_reg_cl" || name == "shrd16_reg_cl" {
                    let (wr, wf) = if name.starts_with("shld") {
                        model_shld16(x, esi_v as u16, ecx_v as u8, fl)
                    } else {
                        model_shrd16(x, esi_v as u16, ecx_v as u8, fl)
                    };
                    let want_edi = (edi_v & 0xffff_0000) | wr as u32;
                    if c.regs[5] != want_edi || (c.flags & flag_mask) != (wf & flag_mask) {
                        return vec![format!(
                            "{name} k={k}: edi={:#x} fl={:#x}, want edi={want_edi:#x} fl={:#x}",
                            c.regs[5],
                            c.flags & flag_mask,
                            wf & flag_mask
                        )];
                    }
                } else {
                    let (wr, wf) = match name {
                        "shld16_mem_imm_1" => model_shld16(x, ebx_v as u16, 1, fl),
                        "shld16_mem_imm_0" => model_shld16(x, ebx_v as u16, 0, fl),
                        "shrd16_mem_imm_4" => model_shrd16(x, ebx_v as u16, 4, fl),
                        "shld16_mem_cl" => model_shld16(x, ebx_v as u16, ecx_v as u8, fl),
                        "shrd16_mem_cl" => model_shrd16(x, ebx_v as u16, ecx_v as u8, fl),
                        _ => unreachable!(),
                    };
                    let lo = u16::from_le_bytes([c.mem[0], c.mem[1]]);
                    let got = u16::from_le_bytes([c.mem[2], c.mem[3]]);
                    let hi = u16::from_le_bytes([c.mem[4], c.mem[5]]);
                    if lo != 0xa55a
                        || hi != 0x5aa5
                        || got != wr
                        || (c.flags & flag_mask) != (wf & flag_mask)
                    {
                        return vec![format!(
                            "{name} k={k}: mem=[{lo:#x},{got:#x},{hi:#x}] fl={:#x}, want {wr:#x} fl={:#x}",
                            c.flags & flag_mask,
                            wf & flag_mask
                        )];
                    }
                }
                Vec::new()
            },
        },
        |_| {},
    );
}

/// Constant-count 16-bit `shld`/`shrd` folds under LLVM `-O2` just as the 32-bit forms do:
/// count 1/4 folds to a single constant funnel shift (`@llvm.fshl.i32`/`@llvm.fshr.i32`) with no
/// count check or `select` when flags are dead, and count 0 folds completely away.
#[test]
fn shld16_constant_count_folds_in_llvm() {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let cases: &[(&str, fn(&mut CodeAssembler) -> Result<(), IcedError>, bool)] = &[
        (
            "shld16_imm1_dead_flags",
            |a| {
                a.shld(di, si, 1)?;
                a.xor(eax, eax)?;
                a.ret()
            },
            true,
        ),
        (
            "shrd16_imm4_dead_flags",
            |a| {
                a.shrd(di, si, 4)?;
                a.xor(eax, eax)?;
                a.ret()
            },
            true,
        ),
        (
            "shld16_imm0",
            |a| {
                a.shld(di, si, 0)?;
                a.ret()
            },
            false,
        ),
        (
            "shld32_imm1_dead_flags",
            |a| {
                a.shld(edi, esi, 1)?;
                a.xor(eax, eax)?;
                a.ret()
            },
            true,
        ),
    ];
    let Some(opt) = crate::tests_ir::tool("opt") else {
        eprintln!("shld16_constant_count_folds_in_llvm: no llvm-tools; skipped");
        return;
    };
    for &(name, build, expect_fsh) in cases {
        let mut a = CodeAssembler::new(32).unwrap();
        build(&mut a).unwrap();
        let bytes = a.assemble(0x1000).unwrap();
        let blocks = tc_blocks(&[(0x1000, &bytes)]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let tf = front::tcfn::form(0x1000, &refs).expect("form");
        let (r, st) = front::tcfn::lower(&tf);
        assert_eq!(st.fallbacks, 0, "{name}");
        let ll = llvm::module_tc(&[&r], &|_| None);
        let mut child = Command::new(&opt)
            .args(["-O2", "-S"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("opt");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(ll.as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{name}: opt failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let opt_ll = String::from_utf8(out.stdout).unwrap();
        assert!(
            !opt_ll.contains("select "),
            "{name}: constant count did not fold away select:\n{opt_ll}"
        );
        assert!(
            !opt_ll.contains("ctpop"),
            "{name}: dead flags were not folded away:\n{opt_ll}"
        );
        if !expect_fsh {
            assert!(
                !opt_ll.contains("shl ") && !opt_ll.contains("lshr "),
                "{name}: count 0 should fold away shifts:\n{opt_ll}"
            );
        }
    }
}
