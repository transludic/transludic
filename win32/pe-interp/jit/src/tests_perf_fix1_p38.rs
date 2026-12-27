//! Regression tests for P38: skip stack bytes below ESP only for the frame-promoted
//! register form that actually drops them, not for portable form or `diff`.

use iced_x86::code_asm::*;

use crate::tests_tcexec_fns::{
    DATA_LEN, Hooks, Out, STACK, STACK_LO, b, check_frames, check_target, diff, fun,
};

fn zero_out() -> Out {
    Out {
        ret: 0,
        regs: [0, 0, 0, 0, 0, 0, STACK, 0],
        sregs: [0; 6],
        flags: 0,
        fpu: (8, [0; 8], 0x037f, 0),
        xmm: [0; 8],
        mmx: [0; 8],
        mem: vec![0x5a; (DATA_LEN + (STACK + 4 - STACK_LO)) as usize],
        plain_fp: 0,
        fp_stores: Vec::new(),
    }
}

#[test]
fn portable_form_and_diff_compare_stack_bytes_below_esp_while_frames_skip_them() {
    // 1. Direct `diff` check: a differing byte strictly below ESP must be reported.
    let mut compiled = zero_out();
    let interp = zero_out();
    let below_esp_off = DATA_LEN as usize + (STACK - 8 - STACK_LO) as usize;
    compiled.mem[below_esp_off] ^= 0xff;
    let bad = diff(&compiled, &interp, 0);
    assert!(
        !bad.is_empty(),
        "P38: diff must not silently ignore differing stack bytes below ESP"
    );

    // 2. A leaf function with a non-escaping local stack slot below entry ESP.
    let mk_case = || {
        fun(
            "p38_local_slot",
            b(|a| {
                a.sub(esp, 8)?;
                a.mov(dword_ptr(esp), eax)?;
                a.mov(dword_ptr(esp + 4), edx)?;
                a.mov(eax, dword_ptr(esp))?;
                a.add(eax, dword_ptr(esp + 4))?;
                a.add(esp, 8)?;
                a.ret()
            }),
            Vec::new(),
        )
    };

    // Frame-promoted register form legitimately promotes the local slots to `%fslot_` and does
    // not write them to guest stack memory below the final ESP, so `check_frames` must pass.
    assert!(check_frames(
        "p38_frames_ok",
        &[mk_case()],
        4,
        &Hooks::none()
    ));

    // In portable form (`check_target`), all guest stack stores must remain observable even
    // strictly below the final ESP. Deleting a dead store below final ESP leaves every register
    // and flag identical, so only the stack window below ESP differs; portable form must catch
    // it rather than silently skipping bytes below ESP.
    let dead_stack_store = fun(
        "p38_dead_stack_store",
        b(|a| {
            a.sub(esp, 4)?;
            a.mov(dword_ptr(esp), 0x1234_5678u32)?;
            a.add(esp, 4)?;
            a.ret()
        }),
        Vec::new(),
    );
    let dropped_store_caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        check_target(
            "p38_portable_catches_dropped_stack_store",
            [dead_stack_store],
            2,
            &Hooks::none(),
            false,
            |ll| {
                let mut dropped = 0usize;
                *ll = ll
                    .lines()
                    .map(|line| {
                        if line.trim_start().starts_with("store i32 305419896,") {
                            dropped += 1;
                            "; dropped stack store for P38 negative check"
                        } else {
                            line
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
                    + "\n";
                assert_eq!(dropped, 1, "expected 1 guest i32 stack store");
            },
        );
    }));
    assert!(
        dropped_store_caught.is_err(),
        "P38: portable form must catch dropped guest stack stores below ESP"
    );
}
