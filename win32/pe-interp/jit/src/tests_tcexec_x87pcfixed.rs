use crate::tests_exec::case;
use crate::tests_tcexec_fns::DATA;
use iced_x86::code_asm::*;
#[test]
fn tc_x87_pc_fixed_dependent_products() {
    use crate::tests_tcexec_fns::{Hooks, check_ir, fun};

    let _pc = crate::tests_exec::pc_scope(false);
    let modes = [
        0x027f, 0x0a7f, 0x0e7f, 0x0b7f, 0x0f7f, 0x087f, 0x0c7f, 0x047f,
    ];
    let cases = [
        // Exact prefix, inverse-check failures, and products whose
        // multiplier needs more than 29 significant bits.
        (1.5, 0.25, -0.25, 2.5),
        (1.0, 2f32.powi(-59), 0.75, -1.5),
        (1.0, -2f32.powi(-59), -0.75, 1.5),
        (1.0, 2f32.powi(-31), 1.0000001, -1.5),
        (1.0, 2f32.powi(-29), -1.0000001, 3.0),
        (-0.0, 0.0, 1.0, -0.0),
        (0.0, 1.0, 2f32.powi(-59), 1.0),
        (f32::from_bits(1), -f32::MIN_POSITIVE, 2.0, f32::MAX),
        (f32::MAX, -f32::MAX, f32::MAX, 0.5),
        (f32::INFINITY, 0.25, 0.0, -2.5),
        (2.5, 1.0, f32::from_bits(0x7f80_0001), 1.0),
    ];
    for shape in 0..4 {
        let (name, body) = case("fixed entry with dependent x87 products", move |a| {
            a.fldcw(word_ptr(DATA + 0x1f0))?;
            let mut join = a.create_label();
            a.fld(dword_ptr(esi))?;
            a.fsub(dword_ptr(esi + 4))?;
            a.fld(dword_ptr(esi + 4))?;
            a.fsubr(dword_ptr(esi))?;
            if shape == 1 {
                a.fcom(dword_ptr(esi))?; // cannot delay corrections across FCOM
            }
            a.fld(st1)?;
            a.fmul(dword_ptr(esi + 8))?;
            a.fld(dword_ptr(esi + 12))?;
            a.fmul_2(st0, st2)?;
            a.fxch(st0, st2)?;
            if shape == 3 {
                // The next product has two dependent inputs. Finish the
                // group before using either, even in popped slots.
                a.fmul_2(st0, st3)?;
            } else {
                a.fmul(dword_ptr(esi + 8))?;
            }
            a.fxch(st0, st3)?;
            a.fmul(dword_ptr(esi + 12))?;
            a.faddp(st1, st0)?;
            a.fxch(st0, st2)?;
            a.faddp(st1, st0)?;
            a.fmul(dword_ptr(esi + 8))?; // start of second reduction
            a.fadd_2(st0, st1)?;
            a.fcom(dword_ptr(esi + 4))?;
            a.fnstsw(ax)?;
            a.test(ebx, 1)?;
            a.jnz(join)?;
            a.fmul(dword_ptr(esi + 8))?;
            a.set_label(&mut join)?;
            a.fadd(dword_ptr(esi + 12))?;
            a.ret()
        });
        check_ir(
            "tc_x87_pc_fixed_dependent_products",
            vec![fun(&name, body, vec![])],
            cases.len() * modes.len() * 2,
            &Hooks {
                prep: &|k, ctx| {
                    let (a, b, c, d) = cases[k / 2 % cases.len()];
                    ctx.cpu.fpu.st_top = 8;
                    ctx.memory
                        .write::<u16>(DATA + 0x1f0, modes[k / 2 / cases.len()]);
                    ctx.cpu.regs.ebx = k as u32 & 1;
                    for (i, v) in [a, b, c, d].into_iter().enumerate() {
                        ctx.memory.write::<f32>(DATA + i as u32 * 4, v);
                    }
                },
                ..Hooks::none()
            },
            |_| {},
        );
    }
}
