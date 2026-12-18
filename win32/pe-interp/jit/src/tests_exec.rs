//! Regions run: each case is assembled into a test Context's guest memory, formed, lowered,
//! compiled to wasm and run by wasmtime, then checked against the interpreter's own steps with
//! the difftest's comparison (`diff_run`: registers, flags, the exit and every byte either side
//! wrote), from many starting states. The interpreter is the oracle here, as in THESEUS_JIT=2.

use std::sync::Mutex;

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::interp_api::{add_code_range, set_enabled};
use runtime::{CPU, Context, Flags, Memory};

use crate::{Ent, Jit, diff_run, front};

/// Case k is assembled at CODE + k * SPAN.
const CODE: u32 = 0x1000;
const SPAN: u32 = 0x100;
const DATA: u32 = 0xC_0000;
const STACK: u32 = 0xF_0000;
/// The return address the stack holds on entry (a frame-0 `ret` leaves the region there).
const DONE: u32 = 0xE_E000;

type Asm = Box<dyn Fn(&mut CodeAssembler) -> Result<(), IcedError>>;

/// The JIT's statics (the engine's memory base, the code ranges): one test at a time.
static SERIAL: Mutex<()> = Mutex::new(());

/// Starting values of interest for the operands.
const VALS: [u32; 13] = [
    0,
    1,
    0x7f,
    0x80,
    0xff,
    0x7fff,
    0x8000,
    0xffff,
    0x7fff_ffff,
    0x8000_0000,
    0xffff_ffff,
    0x1234_5678,
    0xdead_beef,
];

/// The starting state: eax ecx edx ebx esi edi ebp, then flags.
#[derive(Clone, Copy, Debug)]
struct Init {
    regs: [u32; 7],
    flags: u32,
}

/// Every pair of VALS as (eax, ebx), the flags alternately clear and all set. esi and edi
/// point at DATA (the memory cases); ecx is a small count.
fn inits() -> Vec<Init> {
    let mut v = Vec::new();
    for (i, &a) in VALS.iter().enumerate() {
        for (j, &b) in VALS.iter().enumerate() {
            let set = (i + j) % 2 == 1;
            v.push(Init {
                regs: [
                    a,
                    (j as u32 % 5).wrapping_add(1),
                    a ^ b.rotate_left(8),
                    b,
                    DATA,
                    DATA + 0x40,
                    0x0bad_f00d ^ a,
                ],
                // CF PF AF ZF SF OF, and bit 1 (always set).
                flags: if set { 0x8d7 } else { 0x2 },
            });
        }
    }
    v
}

/// Compile every case as one module, then run each from every init through `diff_run`.
/// `lowered`: the cases must lower every instruction (no fallback), so the test covers the
/// front end rather than the interpreter's step.
fn check(cases: Vec<(String, Asm)>, lowered: bool) {
    let _serial = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    set_enabled(true);
    let n = cases.len() as u32;
    assert!(CODE + n * SPAN <= DATA, "too many cases");
    add_code_range(CODE, CODE + n * SPAN, true);
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let mut heads = Vec::new();
    for (k, (name, f)) in cases.iter().enumerate() {
        let at = CODE + k as u32 * SPAN;
        let mut a = CodeAssembler::new(32).unwrap();
        f(&mut a).unwrap_or_else(|e| panic!("{name}: {e}"));
        let bytes = a
            .assemble(at as u64)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(bytes.len() < SPAN as usize, "{name}: {} bytes", bytes.len());
        for (o, b) in bytes.iter().enumerate() {
            ctx.memory.write::<u8>(at + o as u32, *b);
        }
        if lowered {
            let read = |a: u32| ctx.memory.read::<[u8; 15]>(a);
            let plain = |a: u32| (at..at + SPAN).contains(&a);
            let f = front::form(at, &read, &plain).expect("region");
            let (_, st) = front::lower(&f);
            assert_eq!(st.fallbacks, 0, "{name}: falls back");
        }
        heads.push(at);
    }
    let mut j = Jit::new(&ctx);
    j.log_stores = true;
    j.pending = heads.clone();
    j.compile_batch(&ctx);
    let inits = inits();
    for ((name, _), &h) in cases.iter().zip(&heads) {
        let Some(&Ent::Done(i)) = j.map.get(&h) else {
            panic!("{name}: not compiled");
        };
        for (k, init) in inits.iter().enumerate() {
            let [v0, v1, v2, v3, v4, v5, v6] = init.regs;
            let r = &mut ctx.cpu.regs;
            (r.eax, r.ecx, r.edx, r.ebx, r.esi, r.edi, r.ebp) = (v0, v1, v2, v3, v4, v5, v6);
            r.esp = STACK;
            ctx.cpu.flags = Flags::from_bits_retain(init.flags);
            ctx.memory.write::<u32>(STACK, DONE);
            for w in 0..0x40u32 {
                let v = VALS[(k + w as usize) % VALS.len()] ^ w.wrapping_mul(0x0101_0101);
                ctx.memory.write::<u32>(DATA + w * 4, v);
            }
            let ((x, _), bad) = diff_run(&mut j, &mut ctx, i);
            assert!(
                bad.is_empty(),
                "{name}, init {k} {init:x?}: {}",
                bad.join("; ")
            );
            assert!(x.instrs > 0, "{name}: ran nothing");
        }
    }
}

fn case(
    name: impl Into<String>,
    f: impl Fn(&mut CodeAssembler) -> Result<(), IcedError> + 'static,
) -> (String, Asm) {
    (name.into(), Box::new(f))
}

/// The 16 conditional jumps, by condition code (o no b ae e ne be a s ns p np l ge le g).
fn jcc(a: &mut CodeAssembler, cc: usize, l: CodeLabel) -> Result<(), IcedError> {
    match cc {
        0 => a.jo(l),
        1 => a.jno(l),
        2 => a.jb(l),
        3 => a.jae(l),
        4 => a.je(l),
        5 => a.jne(l),
        6 => a.jbe(l),
        7 => a.ja(l),
        8 => a.js(l),
        9 => a.jns(l),
        10 => a.jp(l),
        11 => a.jnp(l),
        12 => a.jl(l),
        13 => a.jge(l),
        14 => a.jle(l),
        _ => a.jg(l),
    }
}

/// A two-operand ALU op in each operand form (register sizes, high bytes, immediates, memory).
macro_rules! forms2 {
    ($a:ident, $op:ident, $form:expr) => {
        match $form {
            0 => $a.$op(eax, ebx),
            1 => $a.$op(ax, bx),
            2 => $a.$op(al, bl),
            3 => $a.$op(ah, bh),
            4 => $a.$op(al, bh),
            5 => $a.$op(eax, -3i32),
            6 => $a.$op(ebx, 0x7fff_ff00i32),
            7 => $a.$op(bl, 0x80i32),
            8 => $a.$op(dword_ptr(esi + 4), eax),
            9 => $a.$op(byte_ptr(edi + 3), bh),
            _ => $a.$op(word_ptr(esi + 2), 0x7f00i32),
        }
    };
}
const FORMS2: usize = 11;

/// Each ALU op, in each form, then each condition (the fused compare-and-branch paths).
fn alu_cases(op: usize) -> Vec<(String, Asm)> {
    let names = ["add", "sub", "and", "or", "xor", "cmp", "test"];
    let mut v = Vec::new();
    for form in 0..FORMS2 {
        for cc in 0..17 {
            let name = format!("{} form {form} cc {cc}", names[op]);
            v.push(case(name, move |a| {
                match op {
                    0 => forms2!(a, add, form),
                    1 => forms2!(a, sub, form),
                    2 => forms2!(a, and, form),
                    3 => forms2!(a, or, form),
                    4 => forms2!(a, xor, form),
                    5 => forms2!(a, cmp, form),
                    _ => forms2!(a, test, form),
                }?;
                // cc 16: no branch (the flags materialised at the exit).
                if cc < 16 {
                    let mut l = a.create_label();
                    jcc(a, cc, l)?;
                    a.lea(edx, dword_ptr(edx + 1))?;
                    a.set_label(&mut l)?;
                }
                a.ret()
            }));
        }
    }
    v
}

#[test]
fn alu_add_sub() {
    check([0, 1].into_iter().flat_map(alu_cases).collect(), true);
}

#[test]
fn alu_logic() {
    check([2, 3, 4].into_iter().flat_map(alu_cases).collect(), true);
}

#[test]
fn alu_cmp_test() {
    check([5, 6].into_iter().flat_map(alu_cases).collect(), true);
}

/// The reg, mem form (not for `test`, which has none).
#[test]
fn alu_reg_mem() {
    let mut v = Vec::new();
    for op in 0..6 {
        for cc in [2, 4, 12, 16] {
            v.push(case(format!("op {op} reg,mem cc {cc}"), move |a| {
                let m = dword_ptr(esi + 8);
                match op {
                    0 => a.add(eax, m),
                    1 => a.sub(eax, m),
                    2 => a.and(eax, m),
                    3 => a.or(eax, m),
                    4 => a.xor(eax, m),
                    _ => a.cmp(eax, m),
                }?;
                if cc < 16 {
                    let mut l = a.create_label();
                    jcc(a, cc, l)?;
                    a.lea(edx, dword_ptr(edx + 1))?;
                    a.set_label(&mut l)?;
                }
                a.ret()
            }));
        }
    }
    check(v, true);
}

/// inc/dec (CF kept) in each form, then each condition.
#[test]
fn inc_dec() {
    let mut v = Vec::new();
    for dec in [false, true] {
        for form in 0..6 {
            for cc in 0..17 {
                v.push(case(
                    format!("inc/dec {dec} form {form} cc {cc}"),
                    move |a| {
                        macro_rules! one {
                            ($x:expr) => {
                                if dec { a.dec($x) } else { a.inc($x) }
                            };
                        }
                        match form {
                            0 => one!(eax),
                            1 => one!(ax),
                            2 => one!(al),
                            3 => one!(ah),
                            4 => one!(dword_ptr(esi + 4)),
                            _ => one!(byte_ptr(edi + 3)),
                        }?;
                        if cc < 16 {
                            let mut l = a.create_label();
                            jcc(a, cc, l)?;
                            a.lea(edx, dword_ptr(edx + 1))?;
                            a.set_label(&mut l)?;
                        }
                        a.ret()
                    },
                ));
            }
        }
    }
    check(v, true);
}

/// The flags across block edges: an op, then all 16 conditions in a chain of blocks (each
/// tests the flags word, not the fused operands; `lea` keeps the flags).
#[test]
fn flags_across_blocks() {
    let mut v = Vec::new();
    for op in 0..4 {
        v.push(case(format!("chain {op}"), move |a| {
            match op {
                0 => a.add(eax, ebx),
                1 => a.sub(al, bl),
                2 => a.dec(eax),
                _ => a.and(ax, bx),
            }?;
            for cc in 0..16 {
                let mut l = a.create_label();
                jcc(a, cc, l)?;
                a.lea(edx, dword_ptr(edx + edx + 1))?;
                a.set_label(&mut l)?;
                a.lea(edx, dword_ptr(edx + edx))?;
            }
            a.ret()
        }));
    }
    check(v, true);
}

/// mov, movzx, movsx, lea; loads, stores and forwarding of stores to later loads.
#[test]
fn moves() {
    let v = vec![
        case("mov r", |a| {
            a.mov(ecx, eax)?;
            a.mov(dx, bx)?;
            a.mov(ah, bl)?;
            a.mov(bl, ah)?;
            a.mov(ch, 0x99i32)?;
            a.mov(esi, 0x1234_5678i32)?;
            a.ret()
        }),
        case("mov m", |a| {
            a.mov(dword_ptr(edi + 4), eax)?;
            a.mov(word_ptr(edi + 9), bx)?;
            a.mov(byte_ptr(edi + 1), bh)?;
            a.mov(ecx, dword_ptr(edi + 4))?;
            a.mov(edx, dword_ptr(edi + 8))?;
            a.mov(ah, byte_ptr(edi + 5))?;
            a.mov(dword_ptr(esi), -1i32)?;
            a.mov(byte_ptr(esi + 2), 0i32)?;
            a.mov(ebx, dword_ptr(esi))?;
            a.ret()
        }),
        case("forward", |a| {
            // Overlapping stores of other sizes, and through another base register.
            a.mov(dword_ptr(esi + 8), eax)?;
            a.mov(byte_ptr(esi + 9), bl)?;
            a.mov(ecx, dword_ptr(esi + 8))?;
            a.mov(dword_ptr(edi - 0x38), ebx)?;
            a.mov(edx, dword_ptr(esi + 8))?;
            a.mov(ebp, dword_ptr(edi - 0x38))?;
            a.ret()
        }),
        case("movzx movsx", |a| {
            a.movzx(ecx, al)?;
            a.movsx(edx, bl)?;
            a.movzx(ebp, bx)?;
            a.movsx(esi, ax)?;
            a.movsx(cx, ah)?;
            a.movzx(dx, bh)?;
            a.movsx(eax, byte_ptr(edi + 1))?;
            a.movzx(ebx, word_ptr(edi + 6))?;
            a.movsx(ebx, word_ptr(edi + 7))?;
            a.ret()
        }),
        case("lea", |a| {
            a.lea(ecx, dword_ptr(eax + ebx * 4 + 0x10))?;
            a.lea(edx, dword_ptr(ebx * 8 - 1))?;
            a.lea(ebp, dword_ptr(eax + eax * 2))?;
            a.lea(esi, dword_ptr(esi + edi - 0x1234))?;
            a.ret()
        }),
    ];
    check(v, true);
}

/// push and pop, of registers, immediates and memory; esp itself.
#[test]
fn stack() {
    let v = vec![
        case("push pop", |a| {
            a.push(eax)?;
            a.push(-2i32)?;
            a.push(dword_ptr(esi + 4))?;
            a.pop(ecx)?;
            a.pop(edx)?;
            a.pop(ebx)?;
            a.ret()
        }),
        case("esp", |a| {
            a.push(esp)?;
            a.pop(eax)?;
            a.push(esp)?;
            a.pop(esp)?;
            a.mov(dword_ptr(esp - 4), ebx)?;
            a.mov(ecx, dword_ptr(esp))?;
            a.ret()
        }),
    ];
    check(v, true);
}

/// Calls the region runs inline: nested, `ret n`, a call in a loop, and a loop long enough to
/// poll.
#[test]
fn calls_and_loops() {
    let v = vec![
        case("inline", |a| {
            let mut f = a.create_label();
            let mut g = a.create_label();
            a.push(ebx)?;
            a.call(f)?;
            a.add(eax, 1i32)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.add(eax, dword_ptr(esp + 4))?;
            a.call(g)?;
            a.ret_1(4i32)?;
            a.set_label(&mut g)?;
            a.sub(eax, ebx)?;
            a.ret()
        }),
        case("call in loop", |a| {
            let mut f = a.create_label();
            let mut top = a.create_label();
            a.mov(ecx, 100i32)?;
            a.set_label(&mut top)?;
            a.call(f)?;
            a.dec(ecx)?;
            a.jne(top)?;
            a.ret()?;
            a.set_label(&mut f)?;
            a.add(eax, ecx)?;
            a.xor(ebx, eax)?;
            a.ret()
        }),
        case("poll", |a| {
            let mut top = a.create_label();
            a.mov(ecx, 300i32)?;
            a.set_label(&mut top)?;
            a.add(eax, ecx)?;
            a.mov(byte_ptr(esi + 1), al)?;
            a.sub(ecx, 1i32)?;
            a.jne(top)?;
            a.ret()
        }),
        case("indirect out", |a| {
            a.mov(ecx, DONE as i32)?;
            a.add(eax, ebx)?;
            a.jmp(ecx)
        }),
    ];
    check(v, true);
}

/// Instructions the front end leaves to the interpreter (fallbacks), between lowered ones: the
/// state goes through the state struct both ways.
#[test]
fn fallbacks() {
    let v = vec![
        case("adc sbb", |a| {
            a.add(eax, ebx)?;
            a.adc(ecx, 0i32)?;
            a.sub(edx, eax)?;
            a.sbb(ebx, ecx)?;
            let mut l = a.create_label();
            a.jb(l)?;
            a.inc(ebp)?;
            a.set_label(&mut l)?;
            a.ret()
        }),
        case("shifts imul neg not", |a| {
            a.shl(eax, 3i32)?;
            a.sar(ebx, 1i32)?;
            a.imul_3(ecx, ebx, 7i32)?;
            a.neg(edx)?;
            a.not(ebp)?;
            a.ret()
        }),
        case("setcc cmov", |a| {
            a.cmp(eax, ebx)?;
            a.setl(cl)?;
            a.cmovb(edx, ebx)?;
            a.ret()
        }),
    ];
    check(v, false);
}
