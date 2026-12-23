//! A store of eight bytes that runs into a page it may not write (deusex-web issue 2444,
//! codexrev13): it faults with nothing stored, not with the bytes before the page changed. Intel
//! SDM vol. 3A 6.5: after a fault the program's state is as before the faulting instruction.

use std::ffi::c_void;
use std::sync::atomic::Ordering;

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::Context;

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{Hooks, check_hooked, fun};
use crate::tests_tcexec_rep::{
    CHILD, FAULT_DST, FAULTING, PROT_READ, SIGSEGV, fault_line, mprotect, on_segv, signal,
};

type Store = fn(&mut CodeAssembler) -> Result<(), IcedError>;

const STORES: [(&str, Store); 8] = [
    ("movq mm", |a| a.movq(qword_ptr(edi), mm1)),
    ("movq xmm", |a| a.movq(qword_ptr(edi), xmm1)),
    ("movntq", |a| a.movntq(qword_ptr(edi), mm1)),
    ("movlps", |a| a.movlps(qword_ptr(edi), xmm1)),
    ("movhps", |a| a.movhps(qword_ptr(edi), xmm1)),
    ("movlpd", |a| a.movlpd(qword_ptr(edi), xmm1)),
    ("movhpd", |a| a.movhpd(qword_ptr(edi), xmm1)),
    ("movsd", |a| a.movsd_2(qword_ptr(edi), xmm1)),
];

/// Each store in a process of its own, which the fault ends.
#[test]
fn eight_byte_store_across_a_bad_page() {
    const NAME: &str = "tests_tcexec_storefault::eight_byte_store_across_a_bad_page";
    const PAGE: usize = 4096;
    let Ok(mode) = std::env::var(CHILD) else {
        for (name, _) in STORES {
            let line = fault_line(NAME, name);
            let end = format!(" past 0 bytes {:02x?}", [0xccu8; 32]);
            assert!(line.ends_with(&end), "{name}: {line}");
        }
        return;
    };
    let store = STORES.iter().find(|(n, _)| *n == mode).expect("a store").1;
    let (name, body) = case(mode, move |a| {
        store(a)?;
        a.ret()
    });
    let prep = |_: usize, ctx: &mut Context| {
        let base = ctx.memory.base_ptr() as usize;
        let host = (base + 0xD_4000).next_multiple_of(PAGE);
        // Half of the store is before the page.
        let at = (host - base) as u32 - 4;
        ctx.cpu.regs.edi = at;
        for i in 0..32 {
            ctx.memory.write::<u8>(at + i, 0xcc);
        }
        let dst = ctx.memory.base_ptr().wrapping_add(at as usize);
        FAULT_DST.store(dst, Ordering::Relaxed);
        let done = unsafe { mprotect(host as *mut c_void, PAGE, PROT_READ) };
        assert_eq!(done, 0, "mprotect");
        FAULTING.store(ctx, Ordering::Relaxed);
        unsafe { signal(SIGSEGV, on_segv as *const () as usize) };
    };
    let hooks = Hooks {
        prep: &prep,
        ..Hooks::none()
    };
    check_hooked("store_fault", vec![fun(&name, body, vec![])], 1, &hooks);
    panic!("no fault");
}
