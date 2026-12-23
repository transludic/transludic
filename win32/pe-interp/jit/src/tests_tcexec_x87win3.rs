//! tc x87 windows (2719): the test of tcir-x87b's win3 (8448fe3ef, shared checked m64 address
//! bases in x87 loops), ported onto codex's implementation of the same optimisation (13435bfa6,
//! llvm_x87.rs `check_displacements`, `m64_ptr`), adapted only in the names its module-text
//! check looks for: codex's shared base `%b<block>_base<k>` and its wrap path `b<block>_wrap`
//! for win3's `m64base` and `m64wrap`.

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Hooks, check_ir, fun};
use iced_x86::code_asm::*;

/// Both address paths must preserve 32-bit effective addresses and guest memory order.
/// Starting EDI at -8 wraps all six displacements into the same test data window.
#[test]
fn tc_x87_window_addresses() {
    let (name, body) = case("m64 loop with wrapping displacements", |a| {
        let mut again = a.create_label();
        a.set_label(&mut again)?;
        for i in 0..6 {
            let d = (DATA + 0x108) as i32 + 8 * i;
            a.fld(qword_ptr(edi + d))?;
            a.fadd(qword_ptr(esi - 8 * i))?;
            a.fstp(qword_ptr(edi + d))?;
        }
        a.dec(ecx)?;
        a.jnz(again)?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &|k, ctx| {
            ctx.cpu.regs.ecx = 2;
            ctx.cpu.regs.esi = DATA + 0x78;
            ctx.cpu.regs.edi = if k == 0 { 0 } else { 0u32.wrapping_sub(8) };
            ctx.cpu.fpu.st_top = 8;
            for i in 0..7 {
                ctx.memory.write::<f64>(DATA + 0x100 + 8 * i, i as f64);
                ctx.memory
                    .write::<f64>(DATA + 0x78 - 8 * i, 1.25 + i as f64);
            }
        },
        ..Hooks::none()
    };
    check_ir(
        "tc_x87_window_addresses",
        vec![fun(&name, body, vec![])],
        2,
        &hooks,
        false,
        |ll| {
            let hot = ll.split("define internal").next().unwrap();
            assert!(hot.contains("getelementptr i8, ptr %b0_base"), "{hot}");
            assert!(hot.contains("b0_wrap:"), "{hot}");
        },
    );
}
