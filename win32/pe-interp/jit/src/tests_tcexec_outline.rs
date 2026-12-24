//! What an x87 window's outlined copy uses of the function it is called from (deusex-web issue
//! 3033). `window` (llvm_x87.rs) writes the window's operations a second time into a function
//! of its own, `@x87_slow_..`, which is given the i32 values they use and no other value of the
//! caller. A whole XMM register moved inside a window was stored there as the caller's vector,
//! a name the copy doesn't have: opt refused the module ("use of undefined value").
//!
//! Each case here has one register class live across such a copy and is compiled for both
//! targets. Its expected values are the instructions' own results (Intel SDM: MOVUPS, MOVAPS,
//! PADDD, MOVQ, EMMS, FLD, FADD, FADDP, FST, FSTP) on exactly representable operands, so they
//! are the same in every rounding mode: `init` gives each rounding control four of the runs,
//! and every one but round-to-nearest takes the outlined copy.

use crate::tests_exec::case;
use crate::tests_tcexec_fns::{DATA, Fun, Hooks, Out, check_target, fun};
use iced_x86::code_asm::*;

/// Each `@x87_slow_` function of the module: its text from the name on.
fn outlined(ll: &str) -> Vec<&str> {
    ll.split("define internal void @x87_slow_")
        .skip(1)
        .map(|f| f.split_once("\n}\n").map_or(f, |(body, _)| body))
        .collect()
}

/// The double the run left at `addr`, in the data window.
fn double_at(o: &Out, addr: u32) -> f64 {
    let at = (addr - DATA) as usize;
    f64::from_le_bytes(o.mem[at..at + 8].try_into().unwrap())
}

/// The cases as one module for the generic target and, on an x86-64 host, one for x86-64; each
/// run from 16 starts (every rounding control), compared with `hooks`' fixed values. The text is
/// looked at last, so that a module opt refuses fails with opt's error.
fn both(name: &str, cases: &dyn Fn() -> Vec<Fun>, hooks: &Hooks, inspect: &dyn Fn(&str)) {
    for native in [false, true] {
        if native && !cfg!(target_arch = "x86_64") {
            continue;
        }
        let name = format!("{name}_{}", if native { "x86_64" } else { "generic" });
        let mut module = String::new();
        check_target(&name, cases(), 16, hooks, false, native, |ll| {
            module.clone_from(ll)
        });
        inspect(&module);
    }
}

const WORDS: [u32; 4] = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];

fn vector(lanes: [u32; 4]) -> u128 {
    lanes
        .iter()
        .rev()
        .fold(0, |v, &lane| v << 32 | u128::from(lane))
}

/// At least `copies` outlined copies store the moved register, as the four dwords they are
/// given, through the CPU's XMM slots; the function itself still stores it whole.
fn stores_lanes(ll: &str, copies: usize) {
    let slow = outlined(ll);
    let moved: Vec<_> = (slow.iter())
        .filter(|f| f.contains(", ptr %xmmb"))
        .collect();
    assert!(
        moved.len() >= copies,
        "outlined copies with XMM moves: {ll}"
    );
    for f in moved {
        assert!(
            !f.contains("<4 x i32>"),
            "a vector in an outlined copy: {ll}"
        );
        let lanes = f.matches("ptr %xmmb, i64 ").count();
        assert!(
            lanes >= 4,
            "{lanes} XMM dword stores in an outlined copy: {ll}"
        );
    }
    assert!(
        ll.contains("store <4 x i32> %"),
        "no whole store left: {ll}"
    );
}

/// movups's 16 bytes go to xmm0 as one vector. movaps xmm3, xmm0 between two x87 instructions
/// is inside their window: before the arithmetic in one case, after it in the other.
#[test]
fn tc_outline_loaded_vector_move() {
    let cases = || {
        let (first, early) = case("a loaded vector moved before the add", |a| {
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.movaps(xmm3, xmm0)?;
            a.fadd(qword_ptr(esi + 0x88))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        let (second, late) = case("a loaded vector moved after the add", |a| {
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.fadd(qword_ptr(esi + 0x88))?;
            a.movaps(xmm3, xmm0)?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        vec![fun(&first, early, vec![]), fun(&second, late, vec![])]
    };
    let hooks = Hooks {
        prep: &|_, ctx| {
            for (i, word) in WORDS.iter().enumerate() {
                ctx.memory.write::<u32>(DATA + 4 * i as u32, *word);
            }
            ctx.memory.write::<f64>(DATA + 0x80, 1.5);
            ctx.memory.write::<f64>(DATA + 0x88, 2.25);
        },
        oracle: &|_, _, c, _| {
            let mut bad = Vec::new();
            let want = vector(WORDS);
            if (c.xmm[0], c.xmm[3]) != (want, want) {
                bad.push(format!("xmm0 {:#x}, xmm3 {:#x}", c.xmm[0], c.xmm[3]));
            }
            if double_at(c, DATA + 0x100) != 3.75 {
                bad.push(format!("1.5 + 2.25 = {}", double_at(c, DATA + 0x100)));
            }
            bad
        },
    };
    both("tc_outline_loaded_vector_move", &cases, &hooks, &|ll| {
        stores_lanes(ll, 2)
    });
}

/// The same move of a packed operation's result (paddd: four wrapping dword sums).
#[test]
fn tc_outline_packed_vector_move() {
    const A: [u32; 4] = [1, 0xffff_ffff, 0x7fff_ffff, 100];
    const B: [u32; 4] = [2, 1, 1, 200];
    const SUM: [u32; 4] = [3, 0, 0x8000_0000, 300];
    let cases = || {
        let (name, body) = case("a packed sum moved inside a window", |a| {
            a.paddd(xmm0, xmm1)?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.movaps(xmm3, xmm0)?;
            a.fadd(qword_ptr(esi + 0x88))?;
            a.fstp(qword_ptr(edi))?;
            a.ret()
        });
        vec![fun(&name, body, vec![])]
    };
    let hooks = Hooks {
        prep: &|_, ctx| {
            ctx.cpu64.xmm[0] = vector(A);
            ctx.cpu64.xmm[1] = vector(B);
            ctx.memory.write::<f64>(DATA + 0x80, 1.5);
            ctx.memory.write::<f64>(DATA + 0x88, 2.25);
        },
        oracle: &|_, _, c, _| {
            let mut bad = Vec::new();
            let want = vector(SUM);
            if (c.xmm[0], c.xmm[1], c.xmm[3]) != (want, vector(B), want) {
                bad.push(format!("xmm0 {:#x}, xmm3 {:#x}", c.xmm[0], c.xmm[3]));
            }
            if double_at(c, DATA + 0x100) != 3.75 {
                bad.push(format!("1.5 + 2.25 = {}", double_at(c, DATA + 0x100)));
            }
            bad
        },
    };
    both("tc_outline_packed_vector_move", &cases, &hooks, &|ll| {
        stores_lanes(ll, 1)
    });
}

/// An MMX register moved inside a window: its two dwords are i32 values of the caller, which
/// the copy is given. The x87 stack is empty at each MMX instruction and emms comes before the
/// next x87 one, so the registers don't meet on a processor either: the pushes use physical
/// register 7, mm0 and mm1 are registers 0 and 1.
#[test]
fn tc_outline_mmx_move() {
    const QWORD: u64 = 0x0123_4567_89ab_cdef;
    let cases = || {
        let (name, body) = case("an MMX register moved inside a window", |a| {
            a.movq(mm0, qword_ptr(esi))?;
            a.emms()?;
            a.fld(qword_ptr(esi + 0x80))?;
            a.fadd(qword_ptr(esi + 0x88))?;
            a.fstp(qword_ptr(edi))?;
            a.movq(mm1, mm0)?;
            a.emms()?;
            a.fld(qword_ptr(esi + 0x90))?;
            a.fadd(qword_ptr(esi + 0x98))?;
            a.fstp(qword_ptr(edi + 8))?;
            a.ret()
        });
        vec![fun(&name, body, vec![])]
    };
    let hooks = Hooks {
        prep: &|_, ctx| {
            ctx.cpu.fpu.st_top = 8;
            ctx.memory.write::<u64>(DATA, QWORD);
            for (i, x) in [1.5, 2.25, -8.0, 0.5].into_iter().enumerate() {
                ctx.memory.write::<f64>(DATA + 0x80 + 8 * i as u32, x);
            }
        },
        oracle: &|_, _, c, _| {
            let mut bad = Vec::new();
            if (c.mmx[0], c.mmx[1]) != (QWORD, QWORD) {
                bad.push(format!("mm0 {:#x}, mm1 {:#x}", c.mmx[0], c.mmx[1]));
            }
            let sums = (double_at(c, DATA + 0x100), double_at(c, DATA + 0x108));
            if sums != (3.75, -7.5) {
                bad.push(format!("1.5 + 2.25 and -8 + 0.5 = {sums:?}"));
            }
            bad
        },
    };
    both("tc_outline_mmx_move", &cases, &hooks, &|ll| {
        let slow = outlined(ll);
        let moved = slow.iter().filter(|f| f.contains("i64 264")).count();
        assert!(moved >= 1, "no outlined copy stores mm1: {ll}");
    });
}

/// x87 values live across outlined copies: the value the function is entered with stays under
/// both windows and is stored at the end, and the first window's push (a movups ends that
/// window) is an operand of the second's add.
#[test]
fn tc_outline_x87_live_values() {
    let cases = || {
        let (name, body) = case("x87 values across two windows", |a| {
            a.fld(qword_ptr(esi + 0x80))?;
            a.movups(xmm0, xmmword_ptr(esi))?;
            a.fld(qword_ptr(esi + 0x88))?;
            a.faddp(st1, st0)?;
            a.fstp(qword_ptr(edi))?;
            a.fst(qword_ptr(edi + 8))?;
            a.ret()
        });
        vec![fun(&name, body, vec![])]
    };
    let hooks = Hooks {
        prep: &|_, ctx| {
            ctx.cpu.fpu.st_top = 8;
            ctx.cpu.fpu.push(2.5);
            for (i, word) in WORDS.iter().enumerate() {
                ctx.memory.write::<u32>(DATA + 4 * i as u32, *word);
            }
            ctx.memory.write::<f64>(DATA + 0x80, 1.5);
            ctx.memory.write::<f64>(DATA + 0x88, 2.25);
        },
        oracle: &|_, _, c, _| {
            let mut bad = Vec::new();
            if c.xmm[0] != vector(WORDS) {
                bad.push(format!("xmm0 {:#x}", c.xmm[0]));
            }
            let got = (double_at(c, DATA + 0x100), double_at(c, DATA + 0x108));
            if got != (3.75, 2.5) {
                bad.push(format!("1.5 + 2.25 and the entry's 2.5: {got:?}"));
            }
            bad
        },
    };
    both("tc_outline_x87_live_values", &cases, &hooks, &|ll| {
        let slow = outlined(ll);
        assert!(!slow.is_empty(), "no outlined copy: {ll}");
    });
}
