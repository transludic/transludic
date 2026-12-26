//! P8: `prove_normal_returns` must treat 64-bit (`Store64`), 128-bit (`Store128`), and x87 f64
//! (`X87::StoreF64`) stores as memory writes that can overwrite `[entry_esp, entry_esp+4)` or
//! escape stack addresses (`llvm_body.rs`).

use crate::llvm::BodyFacts;
use crate::tests_exec::Asm;
use crate::tests_tcexec_body::{at, link_predicted};
use crate::tests_tcexec_fns::{DATA, DONE, b};
use iced_x86::code_asm::*;
use std::collections::HashMap;

fn caller_fn() -> Asm {
    b(|a| {
        a.call(at(1) as u64)?;
        // Must NOT run when callee overwrote its return address to at(2).
        a.mov(eax, 0xbad)?;
        a.ret()
    })
}

fn target_fn() -> Asm {
    b(|a| {
        a.mov(eax, 0x7777)?;
        a.ret()
    })
}

fn setup_redirect(ctx: &mut runtime::Context) {
    // Low dword = at(2), high dword = at(2), lanes 2..3 = at(2) so any 8- or 16-byte store
    // overlapping [esp] writes `at(2)` into the return address slot.
    for off in [0u32, 4, 8, 12] {
        ctx.memory.write::<u32>(DATA + off, at(2));
    }
    ctx.cpu.regs.esi = DATA;
    // Cases 1, 2, and 5 execute MMX instructions; start with an empty x87 stack (st_top = 8)
    // per Intel SDM Vol. 1 §9.6.
    ctx.cpu.fpu = runtime::FPU::default();
}

#[test]
fn wide_stores_overlapping_return_address_disable_normal_ret_and_redirect() {
    let _serial = crate::tests_exec::serial();
    let empty = HashMap::new();

    // 1. Store64 (`movq [esp], mm0`) directly overwriting [esp].
    {
        let writer = b(|a| {
            a.movq(mm0, qword_ptr(esi))?;
            a.movq(qword_ptr(esp), mm0)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p8_store64_direct",
            vec![caller_fn(), writer, target_fn()],
            vec![],
            &empty,
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        assert!(
            l.text[1].contains("%entry_ret"),
            "Store64 at [esp] must not be proved normal_ret:\n{}",
            l.text[1]
        );
        l.run(at(2), setup_redirect);
    }

    // 2. Store64 (`movq [esp - 4], mm0`) spanning [esp-4, esp+4) and clobbering [esp].
    {
        let writer = b(|a| {
            a.movq(mm0, qword_ptr(esi))?;
            a.movq(qword_ptr(esp - 4), mm0)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p8_store64_span",
            vec![caller_fn(), writer, target_fn()],
            vec![],
            &empty,
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        assert!(
            l.text[1].contains("%entry_ret"),
            "Store64 at [esp-4] spanning [esp] must not be proved normal_ret:\n{}",
            l.text[1]
        );
        l.run(at(2), setup_redirect);
    }

    // 3. Store128 (`movups [esp - 12], xmm0`) spanning [esp-12, esp+4) and clobbering [esp].
    {
        let writer = b(|a| {
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.movups(xmmword_ptr(esp - 12), xmm0)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p8_store128_span",
            vec![caller_fn(), writer, target_fn()],
            vec![],
            &empty,
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        assert!(
            l.text[1].contains("%entry_ret"),
            "Store128 at [esp-12] spanning [esp] must not be proved normal_ret:\n{}",
            l.text[1]
        );
        l.run(at(2), setup_redirect);
    }

    // 4. X87::StoreF64 (`fstp qword [esp - 4]`) spanning [esp-4, esp+4) and clobbering [esp].
    {
        let writer = b(|a| {
            a.fld(qword_ptr(esi))?;
            a.fstp(qword_ptr(esp - 4))?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p8_x87_storef64_span",
            vec![caller_fn(), writer, target_fn()],
            vec![],
            &empty,
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        assert!(
            l.text[1].contains("%entry_ret"),
            "X87::StoreF64 at [esp-4] spanning [esp] must not be proved normal_ret:\n{}",
            l.text[1]
        );
        l.run(at(2), setup_redirect);
    }

    // 5. Near miss (zero overhead): wide stores strictly below [esp] stay proved normal_ret.
    {
        let safe = b(|a| {
            a.sub(esp, 32)?;
            a.movq(mm0, qword_ptr(esi))?;
            a.movq(qword_ptr(esp + 24), mm0)?; // [entry_esp - 8, entry_esp)
            // Clear x87 MMX tags before switching to x87 instructions (Intel SDM Vol. 1 §9.6).
            a.emms()?;
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.movups(xmmword_ptr(esp + 16), xmm0)?; // [entry_esp - 16, entry_esp)
            a.fld(qword_ptr(esi))?;
            a.fstp(qword_ptr(esp + 24))?; // [entry_esp - 8, entry_esp)
            a.add(esp, 32)?;
            a.ret()
        });
        let Some(mut l) = link_predicted(
            "p8_wide_below_esp_safe",
            vec![caller_fn(), safe, target_fn()],
            vec![],
            &empty,
            BodyFacts::default(),
            None,
            &[],
        ) else {
            return;
        };
        assert!(
            !l.text[1].contains("%entry_ret"),
            "wide stores strictly below [entry_esp] must stay proved normal_ret:\n{}",
            l.text[1]
        );
        l.run(DONE, setup_redirect);
    }
}
