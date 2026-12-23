//! What tc's store-to-load forwarding knows of memory (front.rs `Fe::mem`) is forgotten after
//! an op that writes memory behind it: rep movs and rep stos (`rep_bulk`, through the runtime's
//! helpers), cmpxchg, cmpxchg8b and lock xadd (`wrote`). Each case stores a word, has the op
//! write over it through another register holding the same address, and loads it again: a
//! value still forwarded is the stored one, not what the op left (deusex-web issue 2778,
//! mutants "IR rep: memory still known after it" and "IR xadd and cmpxchg: forwarded memory
//! kept"). Run whole against the interpreter (tests_tcexec_fns' harness).

use iced_x86::code_asm::*;

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{Fun, check, fun};

fn b(f: impl Fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError> + 'static) -> Asm {
    Box::new(f)
}

/// rep stos and rep movs over a stored word (edi, as ebx: the store's address).
#[test]
fn tc_ops2_forget_rep() {
    let v = vec![
        fun(
            "store; rep stosd over it; load",
            b(|a| {
                a.mov(ebx, edi)?;
                a.mov(dword_ptr(ebx), 0x1122_3344)?;
                a.mov(ecx, 2)?;
                a.rep().stosd()?;
                a.mov(edx, dword_ptr(ebx))?;
                a.ret()
            }),
            Vec::new(),
        ),
        fun(
            "store; rep movsb over it; load",
            b(|a| {
                a.mov(ebx, edi)?;
                a.mov(dword_ptr(ebx), 0x1122_3344)?;
                a.mov(ecx, 3)?;
                a.rep().movsb()?;
                a.mov(edx, dword_ptr(ebx))?;
                a.ret()
            }),
            Vec::new(),
        ),
    ];
    check("tc_ops2_forget_rep", v, 8);
}

/// cmpxchg (equal: the source written), cmpxchg8b (equal: ecx:ebx written) and lock xadd (the
/// sum written), plain and under TC_ATOMICS.
#[test]
fn tc_ops2_forget_xadd_cmpxchg() {
    let mut v = Vec::new();
    for atomics in [false, true] {
        let cases: [(&str, Asm); 3] = [
            (
                "store eax; cmpxchg ecx over it; load",
                b(|a| {
                    a.mov(ebx, edi)?;
                    a.mov(dword_ptr(ebx), eax)?;
                    a.lock().cmpxchg(dword_ptr(edi), ecx)?;
                    a.mov(edx, dword_ptr(ebx))?;
                    a.ret()
                }),
            ),
            (
                "store edx:eax; cmpxchg8b ecx:ebx over it; load",
                b(|a| {
                    a.mov(esi, edi)?;
                    a.mov(dword_ptr(esi), eax)?;
                    a.mov(dword_ptr(esi + 4), edx)?;
                    a.lock().cmpxchg8b(qword_ptr(edi))?;
                    a.mov(eax, dword_ptr(esi))?;
                    a.mov(edx, dword_ptr(esi + 4))?;
                    a.ret()
                }),
            ),
            (
                "store eax; lock xadd ecx over it; load",
                b(|a| {
                    a.mov(ebx, edi)?;
                    a.mov(dword_ptr(ebx), eax)?;
                    a.lock().xadd(dword_ptr(edi), ecx)?;
                    a.mov(edx, dword_ptr(ebx))?;
                    a.ret()
                }),
            ),
        ];
        for (name, body) in cases {
            v.push(Fun {
                atomics,
                ..fun(&format!("{name}, atomics {atomics}"), body, Vec::new())
            });
        }
    }
    check("tc_ops2_forget_xadd_cmpxchg", v, 8);
}
