//! The exit kinds as compiled tc code returns them (runtime exit_kind.rs): small functions
//! through tcfn::form, the LLVM back end, opt and llc, called directly, and the raw 64-bit
//! result read. An ordinary return is the bare return address (EXIT_RET is 0), which is what a
//! compiled caller compares with one constant; every other way out has its kind in the high
//! half. The kinds these functions can't reach are run by their own suites: EXIT_UNWIND
//! (tests_tcexec_fns.rs, calls that return elsewhere), EXIT_GUARD (tests_tcexec_site.rs),
//! EXIT_TRAP and the EXIT_GAP it can come back as (tests_tcexec.rs tc_trap and tc_ir_gap_returns:
//! the `tcir_trap` call), and what the runtime does with each kind by runtime tcir.rs
//! translated_exit_kinds. Nothing writes EXIT_KEPT yet.

use runtime::exit_kind::{self, pack};
use runtime::{CPU, Context, Memory};

use crate::tests_tcexec_fns::{CODE, DONE, STACK, blocks_of, init, load, stubs};
use crate::{front, ir, llvm};

/// The function `code` at CODE, compiled; None without the tools.
fn compile(ctx: &mut Context, code: &[u8], name: &str) -> Option<crate::tests_tcexec_fns::Loaded> {
    ctx.memory.bytes[CODE as usize..][..code.len()].copy_from_slice(code);
    let blocks = blocks_of(code, CODE, &[]);
    let refs = blocks.iter().map(|(p, v)| (*p, &v[..])).collect::<Vec<_>>();
    let f = front::tcfn::form(CODE, &refs).unwrap();
    let r = front::tcfn::lower(&f).0;
    let ll = llvm::module_tc(&[&r], &|_| None);
    load(&ll, &stubs(&Default::default()), name, &[CODE])
}

#[test]
fn tc_exit_kinds_raw() {
    let _serial = crate::tests_exec::serial();
    // The JIT's names are the runtime's numbers.
    assert_eq!(
        (ir::EXIT_RET, ir::EXIT_NEXT, ir::EXIT_JUMP),
        (
            exit_kind::EXIT_RET,
            exit_kind::EXIT_NEXT,
            exit_kind::EXIT_JUMP
        )
    );
    assert_eq!(ir::EXIT_RET, 0);
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    const FAR: u32 = 0x8_0000;
    let rel = (FAR - (CODE + 5)).to_le_bytes();
    let cases: [(&str, Vec<u8>, u32, u64); 5] = [
        // mov eax, 7; ret
        ("ret", vec![0xb8, 7, 0, 0, 0, 0xc3], CODE, u64::from(DONE)),
        // The same, entered at an address that is none of its entries: nothing run.
        (
            "entry",
            vec![0xb8, 7, 0, 0, 0, 0xc3],
            CODE + 1,
            pack(ir::EXIT_ENTRY, CODE + 1),
        ),
        // jmp FAR: out of the function.
        (
            "jump",
            vec![0xe9, rel[0], rel[1], rel[2], rel[3]],
            CODE,
            pack(ir::EXIT_JUMP, FAR),
        ),
        // ret 8: the address popped, kind 0 still.
        ("ret_n", vec![0xc2, 8, 0], CODE, u64::from(DONE)),
        // call FAR (which the stubs' dispatch runs: FAR holds `ret`), then on past the code
        // tc gave the function: the return address is no block of it.
        (
            "next",
            vec![0xe8, rel[0], rel[1], rel[2], rel[3]],
            CODE,
            pack(ir::EXIT_NEXT, CODE + 5),
        ),
    ];
    for (name, code, entry, want) in cases {
        let Some(m) = compile(&mut ctx, &code, &format!("tc_exit_kinds_{name}")) else {
            return;
        };
        init(&mut ctx, 0);
        ctx.memory.bytes[FAR as usize] = 0xc3;
        ctx.cpu.regs.esp = STACK;
        ctx.memory.write::<u32>(STACK, DONE);
        let mem = ctx.memory.base_ptr();
        let cpu = std::ptr::addr_of_mut!(ctx.cpu).cast();
        let got = unsafe { m.fns[0](cpu, mem, entry) };
        assert_eq!(got, want, "{name}: kind {} pc {:#x}", got >> 32, got as u32);
    }
}
