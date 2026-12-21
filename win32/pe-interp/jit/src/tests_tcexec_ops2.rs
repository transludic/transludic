//! tc IR's xlatb, enter (every nesting level), the decimal adjusts (aaa aas daa das aam aad),
//! bt .. btc on a bit string (memory, a register offset beyond the operand), pushfd/popfd's
//! image and push/pop of the segment registers (deusex-web ticket 2421). Each case runs whole
//! against the interpreter (tests_tcexec_fns' harness) from seeded random inputs, and both runs
//! against an oracle that isn't ours. Where the instruction runs the same way in 64-bit mode,
//! that oracle is the host CPU (inline asm). Otherwise it is the Intel SDM's "Operation"
//! pseudo-code (vol. 2A AAA, AAS, DAA, DAS, AAM, AAD, ENTER; vol. 2B PUSH, POP), transcribed
//! here: those instructions are #UD in 64-bit mode, or behave differently there.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;
use runtime::Context;

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{
    DATA, DATA_LEN, Fun, Hooks, Out, STACK, STACK_LO, check, check_hooked, fun,
};

const CF: u32 = 1;
const PF: u32 = 1 << 2;
const AF: u32 = 1 << 4;
const ZF: u32 = 1 << 6;
const SF: u32 = 1 << 7;
const DF: u32 = 1 << 10;
const OF: u32 = 1 << 11;
const ID: u32 = 1 << 21;

/// The inputs' words, at the data window's end: a flags word at IN, then words at IN + 4 ..
const IN: u32 = DATA + 0x1f0;

/// The runs per case.
const RUNS: usize = 256;

/// SplitMix64 of run `k` and a salt: the run's random input.
fn mix(k: usize, salt: u64) -> u64 {
    let mut z = (k as u64)
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .wrapping_add(salt.wrapping_mul(0xbf58_476d_1ce4_e5b9));
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The state a run starts from (after `init` and the test's inputs): the GPRs (eax .. edi, esp,
/// ebp as `Out`), the selectors and the compared windows' bytes (`Out::mem`'s layout).
#[derive(Clone)]
struct Pre {
    regs: [u32; 8],
    sregs: [u16; 6],
    mem: Vec<u8>,
}

fn snapshot(ctx: &Context) -> Pre {
    let g = &ctx.cpu.regs;
    let mem = (DATA..DATA + DATA_LEN)
        .chain(STACK_LO..STACK + 4)
        .map(|a| ctx.memory.read::<u8>(a))
        .collect();
    Pre {
        regs: [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp],
        sregs: [g.cs, g.ds, g.es, g.fs, g.gs, g.ss],
        mem,
    }
}

/// `Out::mem`'s index of guest address `a`.
fn index(a: u32) -> Option<usize> {
    if (DATA..DATA + DATA_LEN).contains(&a) {
        Some((a - DATA) as usize)
    } else if (STACK_LO..STACK + 4).contains(&a) {
        Some((DATA_LEN + a - STACK_LO) as usize)
    } else {
        None
    }
}

/// The dword at `a` in a window image, if all of it is in one.
fn word(mem: &[u8], a: u32) -> Option<u32> {
    let mut v = 0u32;
    for k in 0..4u32 {
        let b = *mem.get(index(a.wrapping_add(k))?)?;
        v |= (b as u32) << (8 * k);
    }
    Some(v)
}

/// Runs `cases` through `check_hooked`: `inputs` sets each run's inputs (after `init`), and
/// `oracle` (the case's name, the state the run started from, the compiled run's end state)
/// lists what differs from the oracle. Both runs are checked, the interpreter's too.
fn run(
    name: &str,
    cases: Vec<(String, Asm)>,
    inputs: impl Fn(usize, &mut Context),
    oracle: impl Fn(&str, &Pre, &Out) -> Vec<String>,
) {
    let pre: RefCell<HashMap<usize, Pre>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut Context| {
        inputs(k, ctx);
        pre.borrow_mut().insert(k, snapshot(ctx));
    };
    let check = |name: &str, k: usize, c: &Out, i: &Out| {
        let Some(p) = pre.borrow().get(&k).cloned() else {
            return vec![format!("no inputs for run {k}")];
        };
        let mut bad: Vec<String> = oracle(name, &p, c)
            .into_iter()
            .map(|s| format!("compiled: {s}"))
            .collect();
        bad.extend(
            oracle(name, &p, i)
                .into_iter()
                .map(|s| format!("interp: {s}")),
        );
        // The harness compares CF PF ZF SF OF; AF, DF and ID too (both runs keep them).
        let more = AF | DF | ID;
        if c.flags & more != i.flags & more {
            bad.push(format!(
                "AF DF ID: compiled {:#x}, interp {:#x}",
                c.flags & more,
                i.flags & more
            ));
        }
        bad
    };
    let v = cases
        .into_iter()
        .map(|(n, body)| {
            let mut f = fun(&n, body, Vec::new());
            // TC_ATOMICS for the cases that name it.
            f.atomics = n.contains("atomic");
            f
        })
        .collect();
    check_hooked(
        name,
        v,
        RUNS,
        &Hooks {
            prep: &prep,
            oracle: &check,
        },
    );
}

fn want<T: PartialEq + std::fmt::Debug>(bad: &mut Vec<String>, what: &str, got: T, want: T) {
    if got != want {
        bad.push(format!("{what} {got:x?}, want {want:x?}"));
    }
}

// ---- bt .. btc on a bit string (host CPU).

/// The host's bt/bts/btr/btc (`op` 0..3) of the bit string at `p` with the bit offset `off`
/// (dword operand, or word: `off`'s low half): CF.
fn native_bit(op: u32, word: bool, p: *mut u8, off: u32) -> bool {
    use std::arch::asm;
    let cf: u8;
    // SAFETY: the callers' offsets keep the access inside the buffer `p` points into.
    unsafe {
        macro_rules! bit {
            ($ins:literal) => {
                asm!(concat!($ins, "\nsetc {c}"), p = in(reg) p, o = in(reg) off, c = out(reg_byte) cf)
            };
        }
        match (op, word) {
            (0, false) => bit!("bt dword ptr [{p}], {o:e}"),
            (1, false) => bit!("bts dword ptr [{p}], {o:e}"),
            (2, false) => bit!("btr dword ptr [{p}], {o:e}"),
            (3, false) => bit!("btc dword ptr [{p}], {o:e}"),
            (0, true) => bit!("bt word ptr [{p}], {o:x}"),
            (1, true) => bit!("bts word ptr [{p}], {o:x}"),
            (2, true) => bit!("btr word ptr [{p}], {o:x}"),
            _ => bit!("btc word ptr [{p}], {o:x}"),
        }
    }
    cf != 0
}

/// bt, bts, btr, btc with a memory operand and a register offset (Intel SDM vol. 2A BT: the
/// offset is signed, -2^31 .. 2^31 - 1 for a dword operand, -2^15 .. 2^15 - 1 for a word; the
/// operand is the dword or word at base + its unit * floor(offset / its bits)). The bit string
/// is the data window around DATA + 0x100, offsets -2048 .. 2047: every unit of the window.
#[test]
fn tc_ops2_bit_string() {
    let mut cases = Vec::new();
    for (op, m) in ["bt", "bts", "btr", "btc"].iter().enumerate() {
        for wd in [false, true] {
            let name = format!(
                "{op}:{m} {} [esi+0x100], reg",
                if wd { "word" } else { "dword" }
            );
            cases.push(case(name, move |a| {
                match (op, wd) {
                    (0, false) => a.bt(dword_ptr(esi + 0x100), eax)?,
                    (1, false) => a.bts(dword_ptr(esi + 0x100), eax)?,
                    (2, false) => a.btr(dword_ptr(esi + 0x100), eax)?,
                    (3, false) => a.btc(dword_ptr(esi + 0x100), eax)?,
                    (0, true) => a.bt(word_ptr(esi + 0x100), ax)?,
                    (1, true) => a.bts(word_ptr(esi + 0x100), ax)?,
                    (2, true) => a.btr(word_ptr(esi + 0x100), ax)?,
                    _ => a.btc(word_ptr(esi + 0x100), ax)?,
                }
                a.ret()
            }));
        }
    }
    run(
        "tc_ops2_bit_string",
        cases,
        |k, ctx| {
            let r = mix(k, 1);
            // -2048 .. 2047, its high half the sign (the word forms read ax).
            ctx.cpu.regs.eax = ((r as u32) & 0xfff).wrapping_sub(0x800);
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let op = name.as_bytes().first().map_or(0, |b| (b - b'0') as u32);
            let wd = name.contains("word [");
            let mut buf = p.mem.get(..DATA_LEN as usize).unwrap_or(&[]).to_vec();
            if buf.len() != DATA_LEN as usize {
                return vec!["window".into()];
            }
            let off = p.regs[0];
            let cf = native_bit(op, wd, buf.as_mut_ptr().wrapping_add(0x100), off);
            want(&mut bad, "CF", c.flags & CF != 0, cf);
            want(
                &mut bad,
                "data window",
                c.mem.get(..DATA_LEN as usize),
                Some(&buf[..]),
            );
            want(&mut bad, "eax", c.regs[0], p.regs[0]);
            bad
        },
    );
}

// ---- pushfd/popfd (host CPU).

/// The flags bits a 64-bit user program can set with popfq and reads back with pushfq
/// unchanged, which the model keeps: CF PF AF ZF SF DF OF and ID (not TF, which traps; not AC,
/// which may check alignment; IF and IOPL aren't the program's).
const SETTABLE: u32 = CF | PF | AF | ZF | SF | DF | OF | ID;

/// The host's pushfq after popfq of `v` (masked to `SETTABLE`): the image's low dword.
fn native_flags(v: u32) -> u32 {
    use std::arch::asm;
    let v = (v & SETTABLE) as u64;
    let out: u64;
    // SAFETY: the flags are restored before the block ends (DF clear, as Rust code expects).
    unsafe {
        asm!(
            "pushfq",
            "push {v}",
            "popfq",
            "pushfq",
            "pop {o}",
            "popfq",
            v = in(reg) v,
            o = out(reg) out,
        );
    }
    out as u32
}

/// popfd of a random word of the settable bits, then pushfd: the image the host pushes, in the
/// bits the model keeps (it leaves out bit 1, always 1 on the CPU, and IF: tc's pushfd pushes
/// the flags word as it is, as the interpreter and Rust mode do).
#[test]
fn tc_ops2_flags_image() {
    run(
        "tc_ops2_flags_image",
        vec![case("popfd, pushfd", |a| {
            a.push(dword_ptr(esi + 0x1f0))?;
            a.popfd()?;
            a.pushfd()?;
            a.pop(dword_ptr(esi + 0x1f4))?;
            a.ret()
        })],
        |k, ctx| {
            let v = mix(k, 2) as u32 & SETTABLE;
            ctx.memory.write::<u32>(IN, v);
        },
        |_, p, c| {
            let mut bad = Vec::new();
            let v = word(&p.mem, IN).unwrap_or(0);
            let host = native_flags(v) & SETTABLE;
            want(&mut bad, "host image", host, v);
            want(
                &mut bad,
                "image",
                word(&c.mem, IN + 4).map(|w| w & SETTABLE),
                Some(host),
            );
            want(&mut bad, "flags", c.flags & SETTABLE, host);
            bad
        },
    );
}

// ---- push and pop of the segment registers (SDM).

/// push cs, ss, ds, es, fs, gs, each over a dword of ones, then pop es, ds, fs, gs, ss from
/// random words. Intel SDM vol. 2B PUSH: a segment register with operand size 32 pushes either
/// the selector zero-extended or (recent processors) a 16-bit move that leaves the upper half;
/// the model zero-extends, and either is accepted. POP: the dword's low half is the selector.
#[test]
fn tc_ops2_sreg_push_pop() {
    run(
        "tc_ops2_sreg_push_pop",
        vec![case("push and pop every segment register", |a| {
            for (n, r) in [cs, ss, ds, es, fs, gs].into_iter().enumerate() {
                a.mov(dword_ptr(esp - 4), -1)?;
                a.push(r)?;
                a.pop(dword_ptr(esi + 0x180 + 4 * n as i32))?;
            }
            for (n, r) in [es, ds, fs, gs, ss].into_iter().enumerate() {
                a.push(dword_ptr(esi + 0x1c0 + 4 * n as i32))?;
                a.pop(r)?;
            }
            a.ret()
        })],
        |k, ctx| {
            for n in 0..5u32 {
                ctx.memory
                    .write::<u32>(DATA + 0x1c0 + 4 * n, mix(k, 3 + n as u64) as u32);
            }
        },
        |_, p, c| {
            let mut bad = Vec::new();
            // Out::sregs: cs, ds, es, fs, gs, ss.
            for (n, s) in [0usize, 5, 1, 2, 3, 4].into_iter().enumerate() {
                let sel = p.sregs.get(s).copied().unwrap_or(0) as u32;
                let got = word(&c.mem, DATA + 0x180 + 4 * n as u32).unwrap_or(0);
                if got != sel && got != (sel | 0xffff_0000) {
                    bad.push(format!("push {n}: {got:#x}, selector {sel:#x}"));
                }
            }
            for (n, s) in [2usize, 1, 3, 4, 5].into_iter().enumerate() {
                let v = word(&p.mem, DATA + 0x1c0 + 4 * n as u32).unwrap_or(0) as u16;
                want(
                    &mut bad,
                    &format!("pop sreg {s}"),
                    c.sregs.get(s).copied(),
                    Some(v),
                );
            }
            want(&mut bad, "esp", c.regs[6], STACK + 4);
            bad
        },
    );
}

// ---- xlatb (host CPU).

/// The host's xlatb with rbx at `table`, al from `eax`: al.
fn native_xlat(table: *const u8, v: u32) -> u8 {
    use std::arch::asm;
    let mut a = v as u64;
    // SAFETY: the table has 256 bytes from `table`; rbx is put back.
    unsafe {
        asm!(
            "xchg {t}, rbx",
            "xlatb",
            "xchg {t}, rbx",
            t = inout(reg) table as u64 => _,
            inout("rax") a,
        );
    }
    a as u8
}

/// xlatb (Intel SDM vol. 2B XLAT: al = [ebx + al], ds), ebx anywhere in the data window's
/// first half, eax random.
#[test]
fn tc_ops2_xlatb() {
    run(
        "tc_ops2_xlatb",
        vec![
            case("xlatb", |a| {
                a.xlatb()?;
                a.ret()
            }),
            case("xlatb twice, al rewritten between", |a| {
                a.xlatb()?;
                a.xor(al, cl)?;
                a.xlatb()?;
                a.ret()
            }),
        ],
        |k, ctx| {
            let r = mix(k, 9);
            ctx.cpu.regs.eax = r as u32;
            ctx.cpu.regs.ebx = DATA + ((r >> 32) as u32 & 0xff);
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let Some(t) = p.regs[3]
                .checked_sub(DATA)
                .and_then(|o| p.mem.get(o as usize..))
            else {
                return vec!["table".into()];
            };
            let mut x = native_xlat(t.as_ptr(), p.regs[0]);
            if name.contains("twice") {
                x = native_xlat(t.as_ptr(), (x ^ p.regs[1] as u8) as u32);
            }
            want(&mut bad, "eax", c.regs[0], (p.regs[0] & !0xff) | x as u32);
            bad
        },
    );
}

// ---- enter (SDM).

/// Intel SDM vol. 2A ENTER, operand and stack size 32: the stack's writes (address, dword), and
/// esp and ebp after it, from `p`'s state.
fn sdm_enter(p: &Pre, size: u32, level: u32) -> (Vec<(u32, u32)>, u32, u32) {
    let nesting = level % 32;
    let (mut nsp, mut nbp) = (p.regs[6], p.regs[7]);
    let mut writes = Vec::new();
    nsp = nsp.wrapping_sub(4);
    writes.push((nsp, nbp));
    let frame_temp = nsp;
    if nesting != 0 {
        if nesting > 1 {
            for _ in 1..nesting {
                nbp = nbp.wrapping_sub(4);
                let v = writes
                    .iter()
                    .rev()
                    .find(|w| w.0 == nbp)
                    .map(|w| w.1)
                    .or_else(|| word(&p.mem, nbp))
                    .unwrap_or(0);
                nsp = nsp.wrapping_sub(4);
                writes.push((nsp, v));
            }
        }
        nsp = nsp.wrapping_sub(4);
        writes.push((nsp, frame_temp));
    }
    nbp = frame_temp;
    nsp = nsp.wrapping_sub(size);
    (writes, nsp, nbp)
}

/// enter size, level for levels 0, 1, 2, 3, 7, 31, 32 (0 mod 32) and 33 (1), ebp at a random
/// dword of the data window's second half; esp and ebp after it stored, then leave.
#[test]
fn tc_ops2_enter() {
    let mut cases = Vec::new();
    for (size, level) in [
        (0x10u32, 0u32),
        (0, 1),
        (0x234, 2),
        (8, 3),
        (0, 7),
        (0x20, 31),
        (4, 32),
        (0xfffc, 33),
    ] {
        cases.push(case(format!("enter {size:#x}, {level}"), move |a| {
            a.enter(size, level)?;
            a.mov(dword_ptr(esi + 0x1f8), esp)?;
            a.mov(dword_ptr(esi + 0x1fc), ebp)?;
            a.leave()?;
            a.ret()
        }));
    }
    run(
        "tc_ops2_enter",
        cases,
        |k, ctx| {
            ctx.cpu.regs.ebp = DATA + 0x100 + 4 * (mix(k, 10) as u32 & 0x3b);
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let mut it = name.trim_start_matches("enter ").split(", ").map(|s| {
                u32::from_str_radix(
                    s.trim_start_matches("0x"),
                    if s.starts_with("0x") { 16 } else { 10 },
                )
            });
            let (Some(Ok(size)), Some(Ok(level))) = (it.next(), it.next()) else {
                return vec![format!("case name {name}")];
            };
            let (writes, nsp, nbp) = sdm_enter(p, size, level);
            want(
                &mut bad,
                "esp after enter",
                word(&c.mem, DATA + 0x1f8),
                Some(nsp),
            );
            want(
                &mut bad,
                "ebp after enter",
                word(&c.mem, DATA + 0x1fc),
                Some(nbp),
            );
            let mut last = HashMap::new();
            for (a, v) in writes {
                last.insert(a, v);
            }
            for (a, v) in last {
                want(&mut bad, &format!("[{a:#x}]"), word(&c.mem, a), Some(v));
            }
            want(&mut bad, "ebp after leave", c.regs[7], p.regs[7]);
            want(&mut bad, "esp after ret", c.regs[6], STACK + 4);
            bad
        },
    );
}

// ---- The decimal adjusts (SDM).

/// Intel SDM vol. 2A's AAA, AAS, DAA, DAS, AAM, AAD (32-bit code) on eax and the flags: eax, the
/// flags, and the flags it defines (the rest are undefined, or unaffected: not checked).
fn sdm_bcd(name: &str, acc: u32, flags: u32) -> (u32, u32, u32) {
    let (mut lo, mut hi) = (acc as u8, (acc >> 8) as u8);
    let mut f = flags;
    let set = |f: &mut u32, bit: u32, on: bool| {
        if on { *f |= bit } else { *f &= !bit }
    };
    let szp = |f: &mut u32, v: u8| {
        set(f, SF, v & 0x80 != 0);
        set(f, ZF, v == 0);
        set(f, PF, v.count_ones() % 2 == 0);
    };
    let af = flags & AF != 0;
    let mnemonic = name.split(' ').next().unwrap_or("");
    let imm = name
        .split(' ')
        .nth(1)
        .and_then(|s| u8::from_str_radix(s.trim_start_matches("0x"), 16).ok())
        .unwrap_or(10);
    let defined = match mnemonic {
        "aaa" | "aas" => {
            if lo & 0x0f > 9 || af {
                let word16 = (hi as u16) << 8 | lo as u16;
                if mnemonic == "aaa" {
                    let word16 = word16.wrapping_add(0x106);
                    (lo, hi) = (word16 as u8, (word16 >> 8) as u8);
                } else {
                    let word16 = word16.wrapping_sub(6);
                    (lo, hi) = (word16 as u8, ((word16 >> 8) as u8).wrapping_sub(1));
                }
                set(&mut f, AF, true);
                set(&mut f, CF, true);
            } else {
                set(&mut f, AF, false);
                set(&mut f, CF, false);
            }
            lo &= 0x0f;
            AF | CF
        }
        "daa" | "das" => {
            let (old_al, old_cf) = (lo, flags & CF != 0);
            set(&mut f, CF, false);
            if lo & 0x0f > 9 || af {
                let (r, carry) = if mnemonic == "daa" {
                    lo.overflowing_add(6)
                } else {
                    lo.overflowing_sub(6)
                };
                lo = r;
                set(&mut f, CF, old_cf || carry);
                set(&mut f, AF, true);
            } else {
                set(&mut f, AF, false);
            }
            if old_al > 0x99 || old_cf {
                lo = if mnemonic == "daa" {
                    lo.wrapping_add(0x60)
                } else {
                    lo.wrapping_sub(0x60)
                };
                set(&mut f, CF, true);
            } else if mnemonic == "daa" {
                set(&mut f, CF, false);
            }
            szp(&mut f, lo);
            CF | AF | SF | ZF | PF
        }
        "aam" => {
            let t = lo;
            hi = t.checked_div(imm).unwrap_or(0);
            lo = t.checked_rem(imm).unwrap_or(0);
            szp(&mut f, lo);
            SF | ZF | PF
        }
        _ => {
            // aad
            let (t_al, t_ah) = (lo, hi);
            lo = t_al.wrapping_add(t_ah.wrapping_mul(imm));
            hi = 0;
            szp(&mut f, lo);
            SF | ZF | PF
        }
    };
    (
        (acc & 0xffff_0000) | (hi as u32) << 8 | lo as u32,
        f,
        defined,
    )
}

/// The flags word's random part for the decimal adjusts' inputs.
const BCD_IN: u32 = CF | PF | AF | ZF | SF | OF;

/// aaa, aas, daa, das, aam and aad (several imm8s) after popfd of random flags (AF among them),
/// on a random eax.
#[test]
fn tc_ops2_bcd() {
    let mut cases = Vec::new();
    for m in ["aaa", "aas", "daa", "das"] {
        cases.push(case(m, move |a| {
            a.push(dword_ptr(esi + 0x1f0))?;
            a.popfd()?;
            match m {
                "aaa" => a.aaa()?,
                "aas" => a.aas()?,
                "daa" => a.daa()?,
                _ => a.das()?,
            }
            a.ret()
        }));
    }
    for (m, imm) in [
        ("aam", 10u32),
        ("aam", 1),
        ("aam", 7),
        ("aam", 0x10),
        ("aam", 0xde),
        ("aam", 0xff),
        ("aad", 10),
        ("aad", 0),
        ("aad", 0x07),
        ("aad", 0xde),
    ] {
        cases.push(case(format!("{m} {imm:#x}"), move |a| {
            a.push(dword_ptr(esi + 0x1f0))?;
            a.popfd()?;
            if m == "aam" {
                a.aam(imm)?;
            } else {
                a.aad(imm)?;
            }
            a.ret()
        }));
    }
    run(
        "tc_ops2_bcd",
        cases,
        |k, ctx| {
            let r = mix(k, 11);
            ctx.cpu.regs.eax = r as u32;
            ctx.memory.write::<u32>(IN, (r >> 32) as u32 & BCD_IN);
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let flags = word(&p.mem, IN).unwrap_or(0);
            let (want_eax, f, defined) = sdm_bcd(name, p.regs[0], flags);
            want(&mut bad, "eax", c.regs[0], want_eax);
            want(&mut bad, "flags (defined)", c.flags & defined, f & defined);
            bad
        },
    );
}

/// Each aaa .. das execution is noted (runtime ops/bcd.rs: AF isn't modelled), and the shared
/// helper (`tcir_bcd`) packs `bcd`'s eax and flags.
#[test]
fn bcd_notes_each_execution() {
    let before = runtime::af_notes();
    let x = runtime::tcir_bcd(runtime::BCD_AAA, 0x0000_000a, 0, 0x1234);
    assert!(runtime::af_notes() > before);
    let (want_eax, flags, _) = sdm_bcd("aaa", 0x0000_000a, 0);
    assert_eq!(x, (flags as u64) << 32 | want_eax as u64);
}

// ---- lock-prefixed read-modify-writes (host CPU).

/// The host's `lock <op>` (`op` 0..6: add sub and or xor inc dec) of `v` into the `bytes`-byte
/// word at `p`, from flags `f` (popfq'd): the flags after it (pushfq's low dword).
fn native_locked(op: usize, bytes: u32, p: *mut u8, v: u32, f: u32) -> u32 {
    use std::arch::asm;
    let f = (f & SETTABLE) as u64;
    let out: u64;
    macro_rules! go {
        ($ins:literal, $r:ident) => {
            // SAFETY: `p` points at `bytes` writable bytes; the flags are put back (DF clear).
            unsafe {
                asm!("pushfq", "push {f}", "popfq", $ins, "pushfq", "pop {o}", "popfq",
                    p = in(reg) p, v = in(reg) v, f = in(reg) f, o = out(reg) out)
            }
        };
    }
    match (op, bytes) {
        (0, 1) => go!("lock add byte ptr [{p}], {v:l}", v),
        (0, 2) => go!("lock add word ptr [{p}], {v:x}", v),
        (0, _) => go!("lock add dword ptr [{p}], {v:e}", v),
        (1, 1) => go!("lock sub byte ptr [{p}], {v:l}", v),
        (1, 2) => go!("lock sub word ptr [{p}], {v:x}", v),
        (1, _) => go!("lock sub dword ptr [{p}], {v:e}", v),
        (2, 1) => go!("lock and byte ptr [{p}], {v:l}", v),
        (2, 2) => go!("lock and word ptr [{p}], {v:x}", v),
        (2, _) => go!("lock and dword ptr [{p}], {v:e}", v),
        (3, 1) => go!("lock or byte ptr [{p}], {v:l}", v),
        (3, 2) => go!("lock or word ptr [{p}], {v:x}", v),
        (3, _) => go!("lock or dword ptr [{p}], {v:e}", v),
        (4, 1) => go!("lock xor byte ptr [{p}], {v:l}", v),
        (4, 2) => go!("lock xor word ptr [{p}], {v:x}", v),
        (4, _) => go!("lock xor dword ptr [{p}], {v:e}", v),
        (5, 1) => go!("lock inc byte ptr [{p}] /* {v:e} */", v),
        (5, 2) => go!("lock inc word ptr [{p}] /* {v:e} */", v),
        (5, _) => go!("lock inc dword ptr [{p}] /* {v:e} */", v),
        (_, 1) => go!("lock dec byte ptr [{p}] /* {v:e} */", v),
        (_, 2) => go!("lock dec word ptr [{p}] /* {v:e} */", v),
        _ => go!("lock dec dword ptr [{p}] /* {v:e} */", v),
    }
    out as u32
}

const LOCKED_OPS: [&str; 7] = ["add", "sub", "and", "or", "xor", "inc", "dec"];

/// lock add .. dec of eax/ax/al (or none) into [esi + 0x100], at each size, with TC_ATOMICS
/// (Op::Locked, the CAS loop) and without (the plain instruction, as Rust mode then), after
/// popfd of random flags; memory and operand random.
#[test]
fn tc_ops2_locked() {
    let mut cases = Vec::new();
    for atomic in [true, false] {
        for (op, m) in LOCKED_OPS.iter().enumerate() {
            for bytes in [1u32, 2, 4] {
                let name = format!(
                    "{op}:{bytes}:lock {m} {}",
                    if atomic { "atomic" } else { "plain" }
                );
                cases.push(case(name, move |a| {
                    a.push(dword_ptr(esi + 0x1f0))?;
                    a.popfd()?;
                    let d8 = byte_ptr(esi + 0x100);
                    let d16 = word_ptr(esi + 0x100);
                    let d32 = dword_ptr(esi + 0x100);
                    let l = a.lock();
                    match (op, bytes) {
                        (0, 1) => l.add(d8, al)?,
                        (0, 2) => l.add(d16, ax)?,
                        (0, _) => l.add(d32, eax)?,
                        (1, 1) => l.sub(d8, al)?,
                        (1, 2) => l.sub(d16, ax)?,
                        (1, _) => l.sub(d32, eax)?,
                        (2, 1) => l.and(d8, al)?,
                        (2, 2) => l.and(d16, ax)?,
                        (2, _) => l.and(d32, eax)?,
                        (3, 1) => l.or(d8, al)?,
                        (3, 2) => l.or(d16, ax)?,
                        (3, _) => l.or(d32, eax)?,
                        (4, 1) => l.xor(d8, al)?,
                        (4, 2) => l.xor(d16, ax)?,
                        (4, _) => l.xor(d32, eax)?,
                        (5, 1) => l.inc(d8)?,
                        (5, 2) => l.inc(d16)?,
                        (5, _) => l.inc(d32)?,
                        (_, 1) => l.dec(d8)?,
                        (_, 2) => l.dec(d16)?,
                        _ => l.dec(d32)?,
                    }
                    a.ret()
                }));
            }
        }
    }
    run(
        "tc_ops2_locked",
        cases,
        |k, ctx| {
            let r = mix(k, 12);
            // Edge values now and then: carries, overflows and zero results at every size.
            let v = match k % 8 {
                0 => 0xffff_ffff,
                1 => 0x8080_8080,
                2 => 0x7f7f_7fff,
                _ => r as u32,
            };
            ctx.cpu.regs.eax = v;
            ctx.memory
                .write::<u32>(DATA + 0x100, (r >> 32) as u32 ^ (k as u32 & 1));
            ctx.memory
                .write::<u32>(IN, mix(k, 13) as u32 & (CF | PF | AF | ZF | SF | OF));
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let mut it = name.split(':');
            let (Some(Ok(op)), Some(Ok(bytes))) = (
                it.next().map(str::parse::<usize>),
                it.next().map(str::parse::<u32>),
            ) else {
                return vec![format!("case name {name}")];
            };
            let mut buf = p.mem.get(..DATA_LEN as usize).unwrap_or(&[]).to_vec();
            if buf.len() != DATA_LEN as usize {
                return vec!["window".into()];
            }
            let f0 = word(&p.mem, IN).unwrap_or(0);
            let host = native_locked(
                op,
                bytes,
                buf.as_mut_ptr().wrapping_add(0x100),
                p.regs[0],
                f0,
            );
            want(
                &mut bad,
                "data window",
                c.mem.get(..DATA_LEN as usize),
                Some(&buf[..]),
            );
            let arith = CF | PF | ZF | SF | OF;
            want(&mut bad, "flags", c.flags & arith, host & arith);
            bad
        },
    );
}

/// Under TC_ATOMICS each lock-prefixed form is the atomic operation (Op::Locked) and stores no
/// other way; without it, a plain load and store. One thread's results can't tell them apart.
#[test]
fn tc_ops2_locked_emits() {
    use crate::{front, ir::Op, ir::verify, llvm};
    // lock <op> [ebx], eax (inc/dec: [ebx]) / ret, as add sub and or xor inc dec.
    let forms: [&[u8]; 7] = [
        &[0xf0, 0x01, 0x03, 0xc3],
        &[0xf0, 0x29, 0x03, 0xc3],
        &[0xf0, 0x21, 0x03, 0xc3],
        &[0xf0, 0x09, 0x03, 0xc3],
        &[0xf0, 0x31, 0x03, 0xc3],
        &[0xf0, 0xff, 0x03, 0xc3],
        &[0xf0, 0xff, 0x0b, 0xc3],
    ];
    for (bytes, m) in forms.iter().zip(LOCKED_OPS) {
        let v: Vec<iced_x86::Instruction> = iced_x86::Decoder::with_ip(32, bytes, 0x1000, 0)
            .iter()
            .collect();
        for on in [false, true] {
            let f = front::tcfn::form(0x1000, &[(0x1000, &v[..])])
                .unwrap_or_else(|e| panic!("lock {m}: not formed: {e:?}"))
                .with_atomics(on);
            let (r, st) = front::tcfn::lower(&f);
            verify(&r).unwrap_or_else(|e| panic!("lock {m}: {e}"));
            assert_eq!(st.fallbacks, 0, "lock {m}");
            let locked = r
                .blocks
                .iter()
                .flat_map(|b| &b.ops)
                .filter(|o| matches!(o, Op::Locked { .. }))
                .count();
            assert_eq!(locked, on as usize, "lock {m}, atomics {on}");
            let ll = llvm::module_tc(&[&r], &|_| None);
            assert_eq!(ll.contains("call i32 @tcir_locked("), on, "lock {m}: {ll}");
        }
    }
}

/// tcir_locked loses no update: two threads each add 1 to one guest word.
#[test]
fn locked_is_atomic() {
    use runtime::tcir::{LOCKED_ADD, tcir_locked};
    const N: u32 = 200_000;
    let mut ctx = crate::tests_exec::test_ctx(0);
    for (size, mask) in [(1u32, 0xffu32), (2, 0xffff), (4, u32::MAX)] {
        ctx.memory.write::<u32>(DATA, 0);
        // SAFETY: `st` is the context's CPU, as compiled code is entered with; the helper only
        // shares its memory, through atomics.
        let st = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        } as usize;
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    gate.wait();
                    for _ in 0..N {
                        unsafe { tcir_locked(st as *mut u8, LOCKED_ADD, size, DATA, 1) };
                    }
                });
            }
        });
        assert_eq!(ctx.memory.read::<u32>(DATA), (2 * N) & mask, "size {size}");
    }
}

// ---- rol and ror by cl (host CPU).

/// The host's rol/ror (`rol`) by cl of the `bytes`-byte `x` from flags `f`: the result and the
/// flags.
fn native_rotate(rol: bool, bytes: u32, x: u32, n: u8, f: u32) -> (u32, u32) {
    use std::arch::asm;
    let f = (f & SETTABLE) as u64;
    let mut v = x;
    let out: u64;
    macro_rules! go {
        ($ins:literal) => {
            // SAFETY: registers only; the flags are put back (DF clear).
            unsafe {
                asm!("pushfq", "push {f}", "popfq", $ins, "pushfq", "pop {o}", "popfq",
                    v = inout(reg) v, f = in(reg) f, o = out(reg) out, in("cl") n)
            }
        };
    }
    match (rol, bytes) {
        (true, 1) => go!("rol {v:l}, cl"),
        (true, 2) => go!("rol {v:x}, cl"),
        (true, _) => go!("rol {v:e}, cl"),
        (false, 1) => go!("ror {v:l}, cl"),
        (false, 2) => go!("ror {v:x}, cl"),
        _ => go!("ror {v:e}, cl"),
    }
    let mask = match bytes {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    };
    (v & mask, out as u32)
}

/// rol and ror by cl of a register and of memory at each size, cl random (counts 0, 1, the
/// width and past it among them), after popfd of random flags. OF is compared at a masked count
/// of 1 only (Intel SDM vol. 2B RCL/RCR/ROL/ROR: undefined at others; the model keeps the
/// 1-bit rule there, which compiled and interpreter runs must share: the harness compares them).
#[test]
fn tc_ops2_rotate_cl() {
    let mut cases = Vec::new();
    for rol in [true, false] {
        for bytes in [1u32, 2, 4] {
            for to_mem in [false, true] {
                let m = if rol { "rol" } else { "ror" };
                let name = format!(
                    "{}:{bytes}:{m} {}, cl",
                    rol as u8,
                    if to_mem { "mem" } else { "edx" }
                );
                cases.push(case(name, move |a| {
                    a.push(dword_ptr(esi + 0x1f0))?;
                    a.popfd()?;
                    match (rol, bytes, to_mem) {
                        (true, 1, false) => a.rol(dl, cl)?,
                        (true, 2, false) => a.rol(dx, cl)?,
                        (true, _, false) => a.rol(edx, cl)?,
                        (false, 1, false) => a.ror(dl, cl)?,
                        (false, 2, false) => a.ror(dx, cl)?,
                        (false, _, false) => a.ror(edx, cl)?,
                        (true, 1, true) => a.rol(byte_ptr(esi + 0x1f8), cl)?,
                        (true, 2, true) => a.rol(word_ptr(esi + 0x1f8), cl)?,
                        (true, _, true) => a.rol(dword_ptr(esi + 0x1f8), cl)?,
                        (false, 1, true) => a.ror(byte_ptr(esi + 0x1f8), cl)?,
                        (false, 2, true) => a.ror(word_ptr(esi + 0x1f8), cl)?,
                        _ => a.ror(dword_ptr(esi + 0x1f8), cl)?,
                    }
                    a.ret()
                }));
            }
        }
    }
    run(
        "tc_ops2_rotate_cl",
        cases,
        |k, ctx| {
            let r = mix(k, 14);
            let n = match k % 6 {
                0 => 0,
                1 => 1,
                2 => 8,
                3 => 16,
                4 => 32,
                _ => (r >> 40) as u32 & 0xff,
            };
            ctx.cpu.regs.ecx = (r as u32 & 0xffff_ff00) | n;
            ctx.cpu.regs.edx = (r >> 16) as u32;
            ctx.memory.write::<u32>(DATA + 0x1f8, (r >> 16) as u32);
            ctx.memory
                .write::<u32>(IN, mix(k, 15) as u32 & (CF | PF | AF | ZF | SF | OF));
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let mut it = name.split(':');
            let (Some(Ok(rol)), Some(Ok(bytes))) = (
                it.next().map(str::parse::<u8>),
                it.next().map(str::parse::<u32>),
            ) else {
                return vec![format!("case name {name}")];
            };
            let to_mem = name.contains("mem");
            let x = if to_mem {
                word(&p.mem, DATA + 0x1f8).unwrap_or(0)
            } else {
                p.regs[2]
            };
            let mask = match bytes {
                1 => 0xff,
                2 => 0xffff,
                _ => u32::MAX,
            };
            let n = p.regs[1] as u8;
            let f0 = word(&p.mem, IN).unwrap_or(0);
            let (r, hf) = native_rotate(rol == 1, bytes, x & mask, n, f0);
            let got = if to_mem {
                word(&c.mem, DATA + 0x1f8).unwrap_or(0)
            } else {
                c.regs[2]
            };
            want(&mut bad, "result", got, (x & !mask) | r);
            let defined = if n & 31 == 1 { CF | OF } else { CF };
            let defined = if n & 31 == 0 {
                CF | PF | ZF | SF | OF
            } else {
                defined
            };
            want(&mut bad, "flags (defined)", c.flags & defined, hf & defined);
            bad
        },
    );
}

// ---- retf, aam 0, port I/O, cli and sti, and the traps.

/// retf and retf imm16 to cs itself (Intel SDM vol. 2B RET, far return to the same privilege
/// level): eip popped, the selector's dword, then imm16 bytes. The harness checks that each run
/// returns to its caller.
#[test]
fn tc_ops2_retf_same_cs() {
    let cases = vec![
        case("0:retf", |a| {
            a.pop(eax)?;
            a.push(cs)?;
            a.push(eax)?;
            a.db(&[0xcb])
        }),
        case("8:retf 8", |a| {
            a.pop(eax)?;
            a.push(0x1111)?;
            a.push(0x2222)?;
            a.push(cs)?;
            a.push(eax)?;
            a.db(&[0xca, 8, 0])
        }),
    ];
    run(
        "tc_ops2_retf_same_cs",
        cases,
        |k, ctx| ctx.cpu.regs.ecx = mix(k, 16) as u32,
        |_, p, c| {
            let mut bad = Vec::new();
            // The caller's return address is popped, and everything the body pushed.
            want(&mut bad, "esp", c.regs[6], p.regs[6].wrapping_add(4));
            want(&mut bad, "ecx", c.regs[1], p.regs[1]);
            want(&mut bad, "sregs", c.sregs, p.sregs);
            bad
        },
    );
}

/// A body whose odd-data runs reach `trap`.
fn on_odd(name: &str, trap: &'static [u8]) -> Fun {
    let body = case("", move |a| {
        let mut l = a.create_label();
        a.mov(eax, dword_ptr(esi))?;
        a.add(dword_ptr(edi), eax)?;
        a.test(al, 1)?;
        a.jnz(l)?;
        a.sub(eax, ecx)?;
        a.ret()?;
        a.set_label(&mut l)?;
        a.push(0x33)?;
        a.push(eax)?;
        a.db(trap)?;
        a.ret()
    })
    .1;
    Fun {
        leaves: true,
        ..fun(name, body, Vec::new())
    }
}

/// What Rust mode leaves to the interpreter's step: ins, outs, bound and into in Windows code,
/// and a retf to another selector (0x33; the harness's cs is 0x1b). The same failure and panic,
/// in the same state (`check`), nothing popped before the retf's.
#[test]
fn tc_ops2_traps() {
    check(
        "tc_ops2_traps",
        vec![
            on_odd("insb", &[0x6c]),
            on_odd("insd", &[0x6d]),
            on_odd("insw", &[0x66, 0x6d]),
            on_odd("rep insb", &[0xf3, 0x6c]),
            on_odd("outsb", &[0x6e]),
            on_odd("outsd", &[0x6f]),
            on_odd("outsw", &[0x66, 0x6f]),
            on_odd("bound eax, [esi]", &[0x62, 0x06]),
            on_odd("into", &[0xce]),
            on_odd("retf to 0x33", &[0xcb]),
            on_odd("retf 8 to 0x33", &[0xca, 8, 0]),
        ],
        16,
    );
}

/// aam 0 (Intel SDM vol. 2A AAM: #DE): the program's handler once a run in each mode of
/// execution, and what it leaves carried on with (DivMode::Resume).
#[test]
fn tc_ops2_aam_zero() {
    use crate::tests_tcexec::{DivMode, with_div_mode};
    const N: usize = 16;
    let body = case("", |a| {
        a.add(ebx, 1)?;
        a.db(&[0xd4, 0x00])?;
        a.adc(ecx, 0)?;
        a.mov(dword_ptr(edi + 4), eax)?;
        a.ret()
    })
    .1;
    let calls = with_div_mode(DivMode::Resume, || {
        check("tc_ops2_aam_zero", vec![fun("aam 0", body, Vec::new())], N)
    });
    assert_eq!(calls as usize, 2 * N, "the handler's calls");
}

/// in, out, cli and sti in Windows code: in reads runtime::port_in at its operand's size (an
/// empty bus is all ones; the VGA status port 3DAh has bits 0 and 3 alone, which the case
/// masks: they follow the clock), and the others change nothing.
#[test]
fn tc_ops2_port_io() {
    // Name: eax's mask of bits the instruction replaces, and their value.
    let cases = vec![
        case("ff:ff:in al, 60h", |a| {
            a.db(&[0xe4, 0x60])?;
            a.ret()
        }),
        case("ffff:ffff:in ax, 60h", |a| {
            a.db(&[0x66, 0xe5, 0x60])?;
            a.ret()
        }),
        case("ffffffff:ffffffff:in eax, 60h", |a| {
            a.db(&[0xe5, 0x60])?;
            a.ret()
        }),
        case("ff:f6:in al, dx (3ffh)", |a| {
            a.mov(dx, 0x3ff)?;
            a.db(&[0xec])?;
            a.and(al, 0xf6)?;
            a.ret()
        }),
        case("ff:0:in al, dx (3dah)", |a| {
            a.mov(dx, 0x3da)?;
            a.db(&[0xec])?;
            a.and(al, 0xf6)?;
            a.ret()
        }),
        case("0:0:out, cli, sti", |a| {
            a.db(&[0xee, 0xe6, 0x60, 0xef, 0xfa, 0xfb])?;
            a.ret()
        }),
    ];
    run(
        "tc_ops2_port_io",
        cases,
        |k, ctx| {
            ctx.cpu.regs.eax = mix(k, 17) as u32;
            ctx.cpu.regs.edx = (mix(k, 17) >> 32) as u32;
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let mut it = name.split(':').map(|s| u32::from_str_radix(s, 16));
            let (Some(Ok(mask)), Some(Ok(v))) = (it.next(), it.next()) else {
                return vec![format!("case name {name}")];
            };
            want(&mut bad, "eax", c.regs[0], p.regs[0] & !mask | v);
            want(&mut bad, "ecx", c.regs[1], p.regs[1]);
            want(&mut bad, "ebx", c.regs[3], p.regs[3]);
            want(&mut bad, "esp", c.regs[6], p.regs[6].wrapping_add(4));
            want(
                &mut bad,
                "data window",
                c.mem.get(..DATA_LEN as usize),
                p.mem.get(..DATA_LEN as usize),
            );
            bad
        },
    );
}
