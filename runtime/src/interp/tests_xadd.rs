//! xadd whose source register is in the destination's address (issue 2738: the processor forms the
//! address once), and register forms, against the host CPU: the interpreter, with and without a
//! lock prefix, and the code tc writes (xadd_tc.txt; tc's codegen/tests_xadd.rs keeps it
//! current).

use super::isa::{locked_step_any, step};
use crate::{CPU, Context, Flags, Memory};

/// tc's output for `FORMS`, as a program's crate has it.
#[allow(warnings, clippy::all)]
mod tc {
    use crate as runtime;
    use crate::*;
    include!("xadd_tc.txt");
}

/// The destination and the source, the instruction, and whether the destination is memory.
const FORMS: [(&str, &[u8], bool); 9] = [
    ("[ecx], ecx", &[0x0f, 0xc1, 0x09], true),
    ("[eax+ecx*4], ecx", &[0x0f, 0xc1, 0x0c, 0x88], true),
    ("[ecx], cl", &[0x0f, 0xc0, 0x09], true),
    ("[ecx], ch", &[0x0f, 0xc0, 0x29], true),
    ("[ecx], cx", &[0x66, 0x0f, 0xc1, 0x09], true),
    ("[ebx], ecx", &[0x0f, 0xc1, 0x0b], true),
    ("eax, eax", &[0x0f, 0xc1, 0xc0], false),
    ("ecx, edx", &[0x0f, 0xc1, 0xd1], false),
    ("al, ah", &[0x0f, 0xc0, 0xe0], false),
];

/// CF PF ZF SF OF (AF isn't modelled).
const ARITH: u32 = 0x8c5;
/// The word addressed, and the guest memory compared.
const AT: u32 = 0x2100;
const WINDOW: std::ops::Range<u32> = 0x2000..0x2800;

/// The host's xadd of form `form`, a memory destination at `p`, on eax, ecx, edx: those after it
/// and the flags.
fn native(form: usize, p: *mut u8, [mut a, mut c, mut d]: [u32; 3]) -> ([u32; 3], u32) {
    let f: u64;
    macro_rules! go {
        ($ins:literal) => {
            // SAFETY: `p` points at 4 writable bytes.
            unsafe {
                std::arch::asm!($ins, "pushfq", "pop {f}",
                    f = out(reg) f, in("rsi") p, inout("eax") a, inout("ecx") c, inout("edx") d)
            }
        };
    }
    match form {
        0 | 1 | 5 => go!("xadd dword ptr [rsi], ecx"),
        2 => go!("xadd byte ptr [rsi], cl"),
        3 => go!("xadd byte ptr [rsi], ch"),
        4 => go!("xadd word ptr [rsi], cx"),
        6 => go!("xadd eax, eax"),
        7 => go!("xadd ecx, edx"),
        _ => go!("xadd al, ah"),
    }
    ([a, c, d], f as u32)
}

/// SplitMix64.
fn mix(k: u64) -> u64 {
    let mut z = k.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// Run `k`'s start for form `form`: eax, ecx, edx, ebx and the word at AT.
fn inputs(form: usize, k: u64) -> ([u32; 4], u32) {
    let r = mix(k * 16 + form as u64);
    let (lo, hi) = (r as u32, (r >> 32) as u32);
    // Every other run the old value is a source that addresses the window too: an address formed
    // again after the source is written then hits another word there.
    let near = k % 2 == 0;
    match form {
        1 => {
            let c = lo;
            let old = if near {
                c.wrapping_add(1 + hi % 64)
            } else {
                hi
            };
            ([AT.wrapping_sub(c.wrapping_mul(4)), c, 0, 0], old)
        }
        0 | 2..=4 => {
            let old = if near { 0x2200 + (lo & 0x1ff) } else { lo };
            ([hi, AT, 0, 0], old)
        }
        _ => ([lo, hi, mix(r) as u32, AT], hi ^ lo.rotate_left(7)),
    }
}

/// `run` on every run of form `form` against the host CPU: the registers, the memory window
/// (the word addressed and every other one) and the flags.
fn check(what: &str, form: usize, mut run: impl FnMut(&mut Context)) {
    let mut c = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x1_0000),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    c.memory.null_page = false;
    for k in 0..256u64 {
        let ([a, cx, d, b], old) = inputs(form, k);
        for at in WINDOW {
            c.memory.write::<u8>(at, at as u8 ^ 0x5a);
        }
        c.memory.write::<u32>(AT, old);
        c.cpu = CPU::default();
        let r = &mut c.cpu.regs;
        (r.eax, r.ecx, r.edx, r.ebx) = (a, cx, d, b);
        c.cpu.flags = Flags::from_bits_retain(mix(k ^ 77) as u32 & ARITH);
        let window = |c: &Context| -> Vec<u8> { WINDOW.map(|a| c.memory.read::<u8>(a)).collect() };
        let mut mem = window(&c);
        let p = mem.as_mut_ptr().wrapping_add((AT - WINDOW.start) as usize);
        let (regs, flags) = native(form, p, [a, cx, d]);
        run(&mut c);
        let (name, r) = (FORMS[form].0, c.cpu.regs);
        assert_eq!(
            [r.eax, r.ecx, r.edx, r.ebx],
            [regs[0], regs[1], regs[2], b],
            "{what} xadd {name}, run {k}: eax, ecx, edx, ebx"
        );
        let got = window(&c);
        let bad = WINDOW.zip(got.iter().zip(&mem)).find(|(_, (x, y))| x != y);
        assert!(
            bad.is_none(),
            "{what} xadd {name}, run {k}: memory (address, (got, native)): {bad:x?}"
        );
        assert_eq!(
            c.cpu.flags.bits() & ARITH,
            flags & ARITH,
            "{what} xadd {name}, run {k}: flags"
        );
    }
}

fn decode(bytes: &[u8]) -> iced_x86::Instruction {
    iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE).decode()
}

/// The interpreter: the ordinary path, that of a lock prefix with threads taking turns, and the
/// atomic one.
#[test]
fn xadd_interpreter_matches_native() {
    let _serial = super::tests::serial();
    for (form, (_, bytes, mem)) in FORMS.iter().enumerate() {
        let i = decode(bytes);
        check("interpreter:", form, |c| {
            step(c, &i);
        });
        if *mem {
            let l = decode(&[&[0xf0], *bytes].concat());
            check("interpreter: lock", form, |c| {
                step(c, &l);
            });
            check("interpreter: atomic lock", form, |c| {
                assert!(locked_step_any(c, &l));
            });
        }
    }
}

/// tc's Rust-mode code, without a lock, with one and TC_ATOMICS off, and atomic.
#[test]
fn xadd_tc_code_matches_native() {
    // One plain function a form, two more a memory form.
    let want = FORMS.iter().map(|(_, _, m)| if *m { 3 } else { 1 }).sum();
    assert_eq!(tc::ALL.len(), want);
    for (form, kind, f) in tc::ALL {
        check(&format!("tc {kind}:"), *form, f);
    }
}
