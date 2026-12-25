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
        // The harness compares CF PF ZF SF OF; DF and ID too (both runs keep them).
        // Compiled code omits unread AF (D2) while the interpreter computes it per SDM;
        // tests with an AF reader (BCD, lahf) check AF in their own oracle.
        let more = DF | ID;
        if c.flags & more != i.flags & more {
            bad.push(format!(
                "DF ID: compiled {:#x}, interp {:#x}",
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

/// pushfd/popfd and pushfw/popfw architectural bit masking (Intel SDM vol. 2B):
/// bit 1 is forced to 1, reserved bits (3, 5, 15, 22..31) and VM/RF are cleared on push,
/// and privileged bits (IF, IOPL, VM, VIF, VIP) are preserved on popfd/popfw.
#[test]
fn tc_ops2_eflags_masking() {
    run(
        "tc_ops2_eflags_masking",
        vec![
            case("popfd 0 and -1, pushfd", |a| {
                a.push(0)?;
                a.popfd()?;
                a.pushfd()?;
                a.pop(eax)?;
                a.push(-1)?;
                a.popfd()?;
                a.pushfd()?;
                a.pop(ebx)?;
                a.cld()?;
                a.ret()
            }),
            case("popfw 0 and 0xffff, pushfw", |a| {
                a.push(0x0020_0000)?; // ID=1
                a.popfd()?;
                a.db(&[0x66, 0x6a, 0x00, 0x66, 0x9d, 0x66, 0x9c, 0x66, 0x58])?; // pushw 0; popfw; pushfw; pop ax
                a.db(&[0x66, 0x6a, 0xff, 0x66, 0x9d, 0x66, 0x9c, 0x66, 0x5b])?; // pushw -1; popfw; pushfw; pop bx
                a.pushfd()?;
                a.pop(ecx)?;
                a.cld()?;
                a.ret()
            }),
        ],
        |k, ctx| {
            // Seed privileged bits (IF / IOPL) on alternating runs to verify preservation.
            let priv_bits = if k & 1 != 0 {
                runtime::Flags::IF_BIT | (3 << 12)
            } else {
                0
            };
            ctx.cpu.flags = runtime::Flags::from_bits_retain(priv_bits);
        },
        |name, _p, c| {
            let mut bad = Vec::new();
            match name {
                "popfd 0 and -1, pushfd" => {
                    want(&mut bad, "popfd 0 bit1", c.regs[0] & 2, 2);
                    want(
                        &mut bad,
                        "popfd 0 clear",
                        c.regs[0] & runtime::Flags::PUSH_CLEAR,
                        0,
                    );
                    want(
                        &mut bad,
                        "popfd -1 clear",
                        c.regs[3] & runtime::Flags::PUSH_CLEAR,
                        0,
                    );
                    want(
                        &mut bad,
                        "popfd -1 user+bit1",
                        c.regs[3] & (runtime::Flags::POPFD_USER | runtime::Flags::FIXED_1),
                        runtime::Flags::POPFD_USER | runtime::Flags::FIXED_1,
                    );
                    // IF and IOPL unchanged between popfd 0 and popfd -1.
                    want(
                        &mut bad,
                        "IF+IOPL preserved",
                        c.regs[0] & 0x3200,
                        c.regs[3] & 0x3200,
                    );
                }
                "popfw 0 and 0xffff, pushfw" => {
                    want(&mut bad, "popfw 0 bit1", c.regs[0] & 2, 2);
                    want(
                        &mut bad,
                        "popfw 0 clear",
                        c.regs[0] & (runtime::Flags::PUSH_CLEAR & 0xffff),
                        0,
                    );
                    want(
                        &mut bad,
                        "popfw -1 user+bit1",
                        c.regs[3] & (runtime::Flags::POPF_USER | runtime::Flags::FIXED_1),
                        runtime::Flags::POPF_USER | runtime::Flags::FIXED_1,
                    );
                    want(&mut bad, "popfw keeps ID", c.regs[1] & ID, ID);
                }
                _ => {}
            }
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

/// Each aaa .. das execution is noted (runtime ops/bcd.rs), and the shared
/// helper (`tcir_bcd`) packs `bcd`'s eax and flags.
#[test]
fn bcd_notes_each_execution() {
    let before = runtime::af_notes();
    let x = runtime::tcir_bcd(runtime::BCD_AAA, 0x0000_000a, 0, 0x1234);
    assert!(runtime::af_notes() > before);
    let (want_eax, flags, _) = sdm_bcd("aaa", 0x0000_000a, 0);
    assert_eq!(x, (flags as u64) << 32 | want_eax as u64);
}

/// Multi-instruction AF + BCD sequences, compiled and interpreted: add/aaa, sub/aas, add/daa,
/// sub/das, the hex-digit idiom `cmp al, 10; sbb al, 0x69; das`, cross-block `add; jmp; aaa`,
/// `lahf`/`sahf` with AF, and `ucomiss`/`ucomisd` clearing AF.
#[test]
fn tc_ops2_af_and_bcd_sequences() {
    let cases = vec![
        case("add_aaa", |a| {
            a.add(al, bl)?;
            a.aaa()?;
            a.ret()
        }),
        case("sub_aas", |a| {
            a.sub(al, bl)?;
            a.aas()?;
            a.ret()
        }),
        case("add_daa", |a| {
            a.add(al, bl)?;
            a.daa()?;
            a.ret()
        }),
        case("sub_das", |a| {
            a.sub(al, bl)?;
            a.das()?;
            a.ret()
        }),
        case("hex_das", |a| {
            a.and(eax, 0x0f)?;
            a.cmp(al, 10)?;
            a.sbb(al, 0x69)?;
            a.das()?;
            a.ret()
        }),
        case("cross_block_aaa", |a| {
            let mut l = a.create_label();
            a.add(al, bl)?;
            a.jmp(l)?;
            a.nop()?;
            a.set_label(&mut l)?;
            a.aaa()?;
            a.ret()
        }),
        case("af_lahf_sahf_ucomi", |a| {
            a.add(al, bl)?;
            a.lahf()?;
            a.mov(ecx, eax)?;
            a.neg(bl)?;
            a.lahf()?;
            a.mov(edx, eax)?;
            a.mov(eax, ecx)?;
            a.sahf()?;
            a.ucomiss(xmm0, xmm1)?;
            a.lahf()?;
            a.ret()
        }),
    ];
    run(
        "tc_ops2_af_and_bcd_sequences",
        cases,
        |k, ctx| {
            let r = mix(k, 17);
            ctx.cpu.regs.eax = (r as u32) & 0xffff;
            ctx.cpu.regs.ebx = ((r >> 16) as u32) & 0xff;
            ctx.cpu.flags = runtime::Flags::from_bits_retain(((r >> 24) as u32) & BCD_IN);
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let a = p.regs[0] as u8;
            let b = p.regs[3] as u8;
            match name {
                "add_aaa" | "cross_block_aaa" => {
                    let sum = a.wrapping_add(b);
                    let af = if ((a ^ b ^ sum) & 0x10) != 0 { AF } else { 0 };
                    let acc = (p.regs[0] & !0xff) | sum as u32;
                    let (want_eax, f, defined) = sdm_bcd("aaa", acc, af);
                    want(&mut bad, "eax", c.regs[0], want_eax);
                    want(&mut bad, "flags", c.flags & defined, f & defined);
                }
                "sub_aas" => {
                    let diff = a.wrapping_sub(b);
                    let af = if ((a ^ b ^ diff) & 0x10) != 0 { AF } else { 0 };
                    let acc = (p.regs[0] & !0xff) | diff as u32;
                    let (want_eax, f, defined) = sdm_bcd("aas", acc, af);
                    want(&mut bad, "eax", c.regs[0], want_eax);
                    want(&mut bad, "flags", c.flags & defined, f & defined);
                }
                "add_daa" => {
                    let (sum, cf) = a.overflowing_add(b);
                    let fl =
                        if cf { CF } else { 0 } | if ((a ^ b ^ sum) & 0x10) != 0 { AF } else { 0 };
                    let acc = (p.regs[0] & !0xff) | sum as u32;
                    let (want_eax, f, defined) = sdm_bcd("daa", acc, fl);
                    want(&mut bad, "eax", c.regs[0], want_eax);
                    want(&mut bad, "flags", c.flags & defined, f & defined);
                }
                "sub_das" => {
                    let (diff, cf) = a.overflowing_sub(b);
                    let fl =
                        if cf { CF } else { 0 } | if ((a ^ b ^ diff) & 0x10) != 0 { AF } else { 0 };
                    let acc = (p.regs[0] & !0xff) | diff as u32;
                    let (want_eax, f, defined) = sdm_bcd("das", acc, fl);
                    want(&mut bad, "eax", c.regs[0], want_eax);
                    want(&mut bad, "flags", c.flags & defined, f & defined);
                }
                "hex_das" => {
                    const HEX: &[u8] = b"0123456789ABCDEF";
                    want(&mut bad, "al", c.regs[0] as u8, HEX[(a & 0x0f) as usize]);
                }
                "af_lahf_sahf_ucomi" => {
                    let sum = a.wrapping_add(b);
                    let want_af1 = ((a ^ b ^ sum) & 0x10) != 0;
                    want(
                        &mut bad,
                        "lahf add AF",
                        ((c.regs[1] >> 8) & 0x10) != 0,
                        want_af1,
                    );
                    want(
                        &mut bad,
                        "lahf add bit1",
                        ((c.regs[1] >> 8) & 0x02) != 0,
                        true,
                    );
                    let want_af2 = (b & 0x0f) != 0;
                    want(
                        &mut bad,
                        "lahf neg AF",
                        ((c.regs[2] >> 8) & 0x10) != 0,
                        want_af2,
                    );
                    want(&mut bad, "ucomiss clears AF", c.flags & AF, 0);
                    want(&mut bad, "lahf ucomiss AF", (c.regs[0] >> 8) & 0x10, 0);
                }
                _ => {}
            }
            bad
        },
    );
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

// ---- xadd, cmpxchg, cmpxchg8b (host CPU).

/// The native runs' copy of the data window: a misaligned locked operand stays inside one cache
/// line (a locked access across two is slow, or refused, on some hosts).
#[repr(align(64))]
struct Window([u8; DATA_LEN as usize]);

/// Where the aligned and the misaligned memory operands are, in the data window.
const CX_AT: u32 = 0x100;
const CX_OFF: u32 = 0x143;

/// `CX_FORMS`' instructions: a the accumulator (eax), c the source (ecx), d the register
/// destination (edx). The rest use one register twice, a high byte, or a register that is in the
/// address too (issue 2738: the processor forms it once; `cx_setup` gives those registers).
const CX_FORMS: [&str; 17] = [
    "xadd [m], c",
    "cmpxchg [m], c",
    "xadd [m+3], c",
    "cmpxchg [m+3], c",
    "xadd a, a",
    "cmpxchg a, c",
    "cmpxchg d, a",
    "xadd d, c",
    "cmpxchg d, c",
    "cmpxchg [a], c",
    "xadd al, ah",
    "cmpxchg ah, cl",
    "cmpxchg cl, ch",
    "cmpxchg [m], a",
    "xadd [c], c",
    "xadd [c], ch",
    "xadd [a+c*4], c",
];

/// The host's `CX_FORMS[form]` of `bytes`-byte operands, a memory one at `p`, on eax, ecx and
/// edx from flags `f`: the registers and the flags after it.
fn native_cx(form: usize, bytes: u32, p: *mut u8, r: [u32; 3], f: u32) -> ([u32; 3], u32) {
    use std::arch::asm;
    let f = (f & SETTABLE) as u64;
    let [mut a, mut c, mut d] = r;
    let out: u64;
    macro_rules! go {
        ($ins:literal) => {
            // SAFETY: `p` points at `bytes` writable bytes; the flags are put back (DF clear).
            unsafe {
                asm!("pushfq", "push {f}", "popfq", $ins, "pushfq", "pop {o}", "popfq",
                    f = in(reg) f, o = out(reg) out, in("rsi") p,
                    inout("eax") a, inout("ecx") c, inout("edx") d)
            }
        };
    }
    match (form, bytes) {
        (0 | 2 | 14 | 16, 1) => go!("lock xadd byte ptr [rsi], cl"),
        (0 | 2 | 14 | 16, 2) => go!("lock xadd word ptr [rsi], cx"),
        (0 | 2 | 14 | 16, _) => go!("lock xadd dword ptr [rsi], ecx"),
        (1 | 3 | 9, 1) => go!("lock cmpxchg byte ptr [rsi], cl"),
        (1 | 3 | 9, 2) => go!("lock cmpxchg word ptr [rsi], cx"),
        (1 | 3 | 9, _) => go!("lock cmpxchg dword ptr [rsi], ecx"),
        (4, 1) => go!("xadd al, al"),
        (4, 2) => go!("xadd ax, ax"),
        (4, _) => go!("xadd eax, eax"),
        (5, 1) => go!("cmpxchg al, cl"),
        (5, 2) => go!("cmpxchg ax, cx"),
        (5, _) => go!("cmpxchg eax, ecx"),
        (6, 1) => go!("cmpxchg dl, al"),
        (6, 2) => go!("cmpxchg dx, ax"),
        (6, _) => go!("cmpxchg edx, eax"),
        (7, 1) => go!("xadd dl, cl"),
        (7, 2) => go!("xadd dx, cx"),
        (7, _) => go!("xadd edx, ecx"),
        (8, 1) => go!("cmpxchg dl, cl"),
        (8, 2) => go!("cmpxchg dx, cx"),
        (8, _) => go!("cmpxchg edx, ecx"),
        (10, _) => go!("xadd al, ah"),
        (11, _) => go!("cmpxchg ah, cl"),
        (12, _) => go!("cmpxchg cl, ch"),
        (15, _) => go!("lock xadd byte ptr [rsi], ch"),
        (_, 1) => go!("lock cmpxchg byte ptr [rsi], al"),
        (_, 2) => go!("lock cmpxchg word ptr [rsi], ax"),
        _ => go!("lock cmpxchg dword ptr [rsi], eax"),
    }
    ([a, c, d], out as u32)
}

/// Where a form's memory operand is, in the data window.
fn cx_off(form: usize) -> u32 {
    if matches!(form, 2 | 3) { CX_OFF } else { CX_AT }
}

/// The registers in a form's address (arithmetic flags lost).
fn cx_setup(a: &mut CodeAssembler, form: usize) -> Result<(), IcedError> {
    match form {
        9 => a.lea(eax, dword_ptr(esi + CX_AT)),
        14 | 15 => a.lea(ecx, dword_ptr(esi + CX_AT)),
        16 => {
            a.and(ecx, 0x3f)?;
            a.imul_3(eax, ecx, -4)?;
            a.lea(eax, dword_ptr(eax + esi + CX_AT))
        }
        _ => Ok(()),
    }
}

/// eax and ecx after `cx_setup`, from those before it.
fn cx_regs(form: usize, [a, c]: [u32; 2]) -> [u32; 2] {
    let at = DATA + CX_AT;
    match form {
        9 => [at, c],
        14 | 15 => [a, at],
        16 => [at - 4 * (c & 0x3f), c & 0x3f],
        _ => [a, c],
    }
}

/// `CX_FORMS[form]` in guest code, `lock`-prefixed or not.
fn cx_body(a: &mut CodeAssembler, form: usize, bytes: u32, lock: bool) -> Result<(), IcedError> {
    let at = match form {
        2 | 3 => esi + CX_OFF,
        9 => eax + 0,
        14 | 15 => ecx + 0,
        16 => eax + ecx * 4,
        _ => esi + CX_AT,
    };
    let (m8, m16, m32) = (byte_ptr(at), word_ptr(at), dword_ptr(at));
    let a = if lock { a.lock() } else { a };
    match (form, bytes) {
        (0 | 2 | 14 | 16, 1) => a.xadd(m8, cl),
        (0 | 2 | 14 | 16, 2) => a.xadd(m16, cx),
        (0 | 2 | 14 | 16, _) => a.xadd(m32, ecx),
        (1 | 3 | 9, 1) => a.cmpxchg(m8, cl),
        (1 | 3 | 9, 2) => a.cmpxchg(m16, cx),
        (1 | 3 | 9, _) => a.cmpxchg(m32, ecx),
        (4, 1) => a.xadd(al, al),
        (4, 2) => a.xadd(ax, ax),
        (4, _) => a.xadd(eax, eax),
        (5, 1) => a.cmpxchg(al, cl),
        (5, 2) => a.cmpxchg(ax, cx),
        (5, _) => a.cmpxchg(eax, ecx),
        (6, 1) => a.cmpxchg(dl, al),
        (6, 2) => a.cmpxchg(dx, ax),
        (6, _) => a.cmpxchg(edx, eax),
        (7, 1) => a.xadd(dl, cl),
        (7, 2) => a.xadd(dx, cx),
        (7, _) => a.xadd(edx, ecx),
        (8, 1) => a.cmpxchg(dl, cl),
        (8, 2) => a.cmpxchg(dx, cx),
        (8, _) => a.cmpxchg(edx, ecx),
        (10, _) => a.xadd(al, ah),
        (11, _) => a.cmpxchg(ah, cl),
        (12, _) => a.cmpxchg(cl, ch),
        (15, _) => a.xadd(m8, ch),
        (_, 1) => a.cmpxchg(m8, al),
        (_, 2) => a.cmpxchg(m16, ax),
        _ => a.cmpxchg(m32, eax),
    }
}

/// The lock variants of a memory form: a compare-and-swap (TC_ATOMICS), the lock ignored
/// (TC_ATOMICS off), and no lock.
const CX_LOCKS: [(&str, bool); 3] = [("lock atomic", true), ("lock plain", true), ("none", false)];

/// xadd and cmpxchg, memory and register forms at each size, locked and not, after popfd of
/// random flags; the compared operands equal in a quarter of the runs, in their low byte or word
/// only in another.
#[test]
fn tc_ops2_xadd_cmpxchg() {
    let mut cases = Vec::new();
    for (form, m) in CX_FORMS.iter().enumerate() {
        let high = matches!(form, 10..=12 | 15);
        for bytes in if high { &[1u32][..] } else { &[1, 2, 4] } {
            let bytes = *bytes;
            let off = cx_off(form);
            let locks = if m.contains('[') {
                &CX_LOCKS[..]
            } else {
                &CX_LOCKS[2..]
            };
            for &(l, lock) in locks {
                cases.push(case(format!("{form}:{bytes}:{m} {l}"), move |a| {
                    cx_setup(a, form)?;
                    a.push(dword_ptr(esi + 0x1f0))?;
                    a.popfd()?;
                    // Read before and after: a value kept from the first would be stale.
                    a.mov(edi, dword_ptr(esi + off))?;
                    cx_body(a, form, bytes, lock)?;
                    a.mov(ebx, dword_ptr(esi + off))?;
                    a.ret()
                }));
            }
        }
    }
    run(
        "tc_ops2_xadd_cmpxchg",
        cases,
        |k, ctx| {
            let r = mix(k, 21);
            let mut acc = match k % 8 {
                0 => 0x8000_0000,
                1 => 0x7fff_7f7f,
                _ => r as u32,
            };
            let mut src = mix(k, 22) as u32;
            if k % 16 == 5 {
                // Forms 11 and 12: ah and cl as al.
                acc = acc & !0xff00 | (acc & 0xff) << 8;
                src = src & !0xff | acc & 0xff;
            }
            let other = match k % 4 {
                0 => acc,
                1 => acc ^ [0x100, 0x1_0000][k / 4 % 2],
                // Form 9 compares its own address.
                2 => DATA + CX_AT,
                // As an address (forms 14 .. again after the source is written): another word
                // of the window, or of its index.
                _ if k % 8 == 3 => DATA + 0x180 + (r >> 32) as u32 % 0x40,
                _ => (r >> 32) as u32,
            };
            let g = &mut ctx.cpu.regs;
            (g.eax, g.ecx, g.edx) = (acc, src, other);
            ctx.memory.write::<u32>(DATA + CX_AT, other);
            ctx.memory.write::<u32>(DATA + CX_OFF, other);
            ctx.memory
                .write::<u32>(IN, mix(k, 23) as u32 & (CF | PF | AF | ZF | SF | OF));
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let mut it = name.split(':');
            let (Some(Ok(form)), Some(Ok(bytes))) = (
                it.next().map(str::parse::<usize>),
                it.next().map(str::parse::<u32>),
            ) else {
                return vec![format!("case name {name}")];
            };
            let Some(Ok(w)) = p.mem.get(..DATA_LEN as usize).map(TryInto::try_into) else {
                return vec!["window".into()];
            };
            let mut buf = Window(w);
            let f0 = word(&p.mem, IN).unwrap_or(0);
            let [acc, src] = cx_regs(form, [p.regs[0], p.regs[1]]);
            let off = cx_off(form);
            let at = buf.0.as_mut_ptr().wrapping_add(off as usize);
            let (r, f) = native_cx(form, bytes, at, [acc, src, p.regs[2]], f0);
            want(
                &mut bad,
                "data window",
                c.mem.get(..DATA_LEN as usize),
                Some(&buf.0[..]),
            );
            let v = word(&buf.0, DATA + off).unwrap_or(0);
            want(
                &mut bad,
                "eax, ecx, edx, ebx (the word reloaded)",
                &c.regs[..4],
                &[r[0], r[1], r[2], v][..],
            );
            let arith = CF | PF | ZF | SF | OF;
            want(&mut bad, "flags", c.flags & arith, f & arith);
            bad
        },
    );
}

/// The host's `lock cmpxchg8b [p]` on eax, ecx, edx, ebx from flags `f`: eax, edx, the flags.
fn native_cx8(p: *mut u8, [a, c, d, b]: [u32; 4], f: u32) -> (u32, u32, u32) {
    let (mut a, mut d) = (a, d);
    let mut f = (f & SETTABLE) as u64;
    // SAFETY: `p` points at 8 writable bytes; rbx (LLVM's) and the flags are put back.
    unsafe {
        std::arch::asm!(
            "xchg r8, rbx", "pushfq", "push rdi", "popfq", "lock cmpxchg8b qword ptr [rsi]",
            "pushfq", "pop rdi", "popfq", "xchg r8, rbx",
            in("rsi") p, inout("rdi") f, inout("r8") b as u64 => _,
            inout("eax") a, inout("edx") d, in("ecx") c)
    }
    (a, d, f as u32)
}

/// cmpxchg8b, locked and not, aligned, misaligned and at an address held in eax: edx:eax equal
/// to the 8 bytes, or to one half of them, or neither.
#[test]
fn tc_ops2_cmpxchg8b() {
    let mut cases = Vec::new();
    for (form, m) in ["[m]", "[m+3]", "[a]"].iter().enumerate() {
        for (l, lock) in CX_LOCKS {
            cases.push(case(format!("{form}:cmpxchg8b {m} {l}"), move |a| {
                a.push(dword_ptr(esi + 0x1f0))?;
                a.popfd()?;
                let at = match form {
                    0 => esi + CX_AT,
                    1 => esi + CX_OFF,
                    _ => {
                        a.lea(eax, dword_ptr(esi + CX_AT))?;
                        eax + 0
                    }
                };
                let at = qword_ptr(at);
                if lock {
                    a.lock().cmpxchg8b(at)?;
                } else {
                    a.cmpxchg8b(at)?;
                }
                a.ret()
            }));
        }
    }
    run(
        "tc_ops2_cmpxchg8b",
        cases,
        |k, ctx| {
            let (r, n) = (mix(k, 24), mix(k, 25));
            let g = &mut ctx.cpu.regs;
            (g.eax, g.edx) = (r as u32, (r >> 32) as u32);
            (g.ebx, g.ecx) = (n as u32, (n >> 32) as u32);
            // Form 2 compares its own address in the low half.
            let lo = if k % 8 < 4 { r as u32 } else { DATA + CX_AT };
            let hi = (r >> 32) as u32;
            let (lo, hi) = match k % 4 {
                0 => (lo, hi),
                1 => (lo, hi ^ 0x8000_0000),
                2 => (lo ^ 1, hi),
                _ => (!lo, !hi),
            };
            for at in [CX_AT, CX_OFF] {
                ctx.memory.write::<u32>(DATA + at, lo);
                ctx.memory.write::<u32>(DATA + at + 4, hi);
            }
            ctx.memory
                .write::<u32>(IN, mix(k, 26) as u32 & (CF | PF | AF | ZF | SF | OF));
        },
        |name, p, c| {
            let mut bad = Vec::new();
            let Some(Ok(form)) = name.split(':').next().map(str::parse::<usize>) else {
                return vec![format!("case name {name}")];
            };
            let Some(Ok(w)) = p.mem.get(..DATA_LEN as usize).map(TryInto::try_into) else {
                return vec!["window".into()];
            };
            let mut buf = Window(w);
            let f0 = word(&p.mem, IN).unwrap_or(0);
            let acc = if form == 2 { DATA + CX_AT } else { p.regs[0] };
            let off = if form == 1 { CX_OFF } else { CX_AT };
            let at = buf.0.as_mut_ptr().wrapping_add(off as usize);
            let r = [acc, p.regs[1], p.regs[2], p.regs[3]];
            let (a, d, f) = native_cx8(at, r, f0);
            want(
                &mut bad,
                "data window",
                c.mem.get(..DATA_LEN as usize),
                Some(&buf.0[..]),
            );
            want(
                &mut bad,
                "eax, ecx, edx, ebx",
                &c.regs[..4],
                &[a, r[1], d, r[3]][..],
            );
            // The flags but ZF are kept (AF too).
            let all = CF | PF | AF | ZF | SF | OF;
            want(&mut bad, "flags", c.flags & all, f & all);
            bad
        },
    );
}

/// Under TC_ATOMICS a locked xadd, cmpxchg or cmpxchg8b is one runtime call (a helper in tc's
/// coverage columns) and stores no other way; without the lock, or without TC_ATOMICS, none.
/// A lock prefix on a form not lowered with it is refused, by that name.
#[test]
fn tc_ops2_cmpxchg_emits() {
    use crate::{front, ir::Op, ir::verify, llvm};
    use iced_x86::{Decoder, Instruction, Mnemonic};
    let decode = |bytes: &[u8]| -> Vec<Instruction> {
        Decoder::with_ip(32, bytes, 0x1000, 0).iter().collect()
    };
    // <op> [ebx], ecx (cmpxchg8b [ebx]) / ret.
    let forms: [(&[u8], &str); 3] = [
        (&[0x0f, 0xc1, 0x0b, 0xc3], "call i32 @tcir_locked("),
        (&[0x0f, 0xb1, 0x0b, 0xc3], "call i32 @tcir_cmpxchg("),
        (&[0x0f, 0xc7, 0x0b, 0xc3], "call i64 @tcir_cmpxchg8b("),
    ];
    for (bytes, call) in forms {
        for (lock, on) in [(true, true), (true, false), (false, true), (false, false)] {
            let mut b = if lock { vec![0xf0] } else { Vec::new() };
            b.extend_from_slice(bytes);
            let v = decode(&b);
            let f = front::tcfn::form(0x1000, &[(0x1000, &v[..])])
                .unwrap_or_else(|e| panic!("{call}: not formed: {e:?}"))
                .with_atomics(on);
            let (r, st) = front::tcfn::lower(&f);
            verify(&r).unwrap_or_else(|e| panic!("{call}: {e}"));
            assert_eq!(st.fallbacks, 0, "{call}");
            let atomic = lock && on;
            assert_eq!(r.helper_ops().helpers, atomic as u32, "{call} {lock} {on}");
            assert_eq!(r.helper_ops().steps, 0, "{call}");
            let stores = r
                .blocks
                .iter()
                .flat_map(|b| &b.ops)
                .filter(|o| matches!(o, Op::Store { .. }))
                .count();
            assert!(!atomic || stores == 0, "{call}: {stores} stores");
            let ll = llvm::module_tc(&[&r], &|_| None);
            assert_eq!(ll.contains(call), atomic, "{lock} {on}: {ll}");
        }
    }
    // lock not dword ptr [ebx] / ret.
    let v = decode(&[0xf0, 0xf7, 0x13, 0xc3]);
    let e = front::tcfn::form(0x1000, &[(0x1000, &v[..])])
        .err()
        .expect("refused");
    assert_eq!(
        (e.at, e.mnemonic, e.why),
        (0x1000, Mnemonic::Not, "unsupported lock")
    );
    assert_eq!(
        front::tcfn::blockers(&[(0x1000, &v[..])]),
        [("unsupported lock", Mnemonic::Not)]
    );
}

/// tcir_cmpxchg and tcir_cmpxchg8b lose no update: two threads each add 1 to one guest word
/// with a compare-and-swap loop.
#[test]
fn cmpxchg_is_atomic() {
    use runtime::tcir::{tcir_cmpxchg, tcir_cmpxchg8b};
    const N: u32 = 100_000;
    let mut ctx = crate::tests_exec::test_ctx(0);
    for (size, mask) in [
        (1u32, 0xffu64),
        (2, 0xffff),
        (4, u32::MAX as u64),
        (8, u64::MAX),
    ] {
        // 8 bytes: from just below a carry into the high half.
        let from = if size == 8 { u32::MAX as u64 - 5 } else { 0 };
        ctx.memory.write::<u64>(DATA, from);
        // SAFETY: `st` is the context's CPU, as compiled code is entered with; the helpers only
        // share its memory, through atomics.
        let st = unsafe {
            (&mut ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu))
        } as usize;
        let gate = std::sync::Barrier::new(2);
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    gate.wait();
                    let mut old = from;
                    for _ in 0..N {
                        loop {
                            let new = old.wrapping_add(1) & mask;
                            let st = st as *mut u8;
                            let got = if size == 8 {
                                unsafe { tcir_cmpxchg8b(st, DATA, old, new) }
                            } else {
                                (unsafe { tcir_cmpxchg(st, size, DATA, old as u32, new as u32) })
                                    as u64
                            };
                            if got == old {
                                break;
                            }
                            old = got;
                        }
                    }
                });
            }
        });
        let want = from.wrapping_add(2 * N as u64) & mask;
        assert_eq!(ctx.memory.read::<u64>(DATA) & mask, want, "size {size}");
    }
}

// ---- The rotates by cl, rcl and rcr by an immediate (host CPU).

/// The host's rotate `op` by cl of the `bytes`-byte `x` from flags `f`: the result and the
/// flags.
fn native_rotate(op: &str, bytes: u32, x: u32, n: u8, f: u32) -> (u32, u32) {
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
    match (op, bytes) {
        ("rol", 1) => go!("rol {v:l}, cl"),
        ("rol", 2) => go!("rol {v:x}, cl"),
        ("rol", _) => go!("rol {v:e}, cl"),
        ("ror", 1) => go!("ror {v:l}, cl"),
        ("ror", 2) => go!("ror {v:x}, cl"),
        ("ror", _) => go!("ror {v:e}, cl"),
        ("rcl", 1) => go!("rcl {v:l}, cl"),
        ("rcl", 2) => go!("rcl {v:x}, cl"),
        ("rcl", _) => go!("rcl {v:e}, cl"),
        (_, 1) => go!("rcr {v:l}, cl"),
        (_, 2) => go!("rcr {v:x}, cl"),
        _ => go!("rcr {v:e}, cl"),
    }
    let mask = match bytes {
        1 => 0xff,
        2 => 0xffff,
        _ => u32::MAX,
    };
    (v & mask, out as u32)
}

/// `$op` on edx's or the data word's low `$bytes` by `$n`.
macro_rules! rotate {
    ($a:ident, $op:ident, $bytes:ident, $to_mem:ident, $n:expr) => {
        match ($bytes, $to_mem) {
            (1, false) => $a.$op(dl, $n),
            (2, false) => $a.$op(dx, $n),
            (_, false) => $a.$op(edx, $n),
            (1, true) => $a.$op(byte_ptr(esi + 0x1f8), $n),
            (2, true) => $a.$op(word_ptr(esi + 0x1f8), $n),
            (_, true) => $a.$op(dword_ptr(esi + 0x1f8), $n),
        }
    };
}

/// Runs of rotates of a register and of memory at each size after popfd of random flags. Each
/// case is (op, the immediate count or None for cl); cl is random (counts 0, 1, 8, 16, the
/// widths + 1, 32 and past them among them). OF is compared at a masked count of 1 only (Intel
/// SDM vol. 2B RCL/RCR/ROL/ROR: undefined at others; the model keeps the 1-bit rule there, which
/// compiled and interpreter runs must share: the harness compares them).
fn rotates(name: &str, forms: &[(&'static str, Option<u32>)]) {
    let mut cases = Vec::new();
    for &(op, imm) in forms {
        for bytes in [1u32, 2, 4] {
            for to_mem in [false, true] {
                let by = imm.map_or("cl".to_string(), |n| n.to_string());
                let what = if to_mem { "mem" } else { "edx" };
                cases.push(case(format!("{op}:{bytes}:{by}:{what}"), move |a| {
                    a.push(dword_ptr(esi + 0x1f0))?;
                    a.popfd()?;
                    match (op, imm) {
                        ("rol", None) => rotate!(a, rol, bytes, to_mem, cl)?,
                        ("ror", None) => rotate!(a, ror, bytes, to_mem, cl)?,
                        ("rcl", None) => rotate!(a, rcl, bytes, to_mem, cl)?,
                        ("rcl", Some(n)) => rotate!(a, rcl, bytes, to_mem, n)?,
                        ("rcr", Some(n)) => rotate!(a, rcr, bytes, to_mem, n)?,
                        _ => rotate!(a, rcr, bytes, to_mem, cl)?,
                    }
                    a.ret()
                }));
            }
        }
    }
    run(
        name,
        cases,
        |k, ctx| {
            let r = mix(k, 14);
            let n = match k % 8 {
                0 => 0,
                1 => 1,
                2 => 8,
                3 => 16,
                4 => 32,
                5 => 9,
                6 => 17,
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
            let v: Vec<&str> = name.split(':').collect();
            let &[op, bytes, by, what] = v.as_slice() else {
                return vec![format!("case name {name}")];
            };
            let Ok(bytes) = bytes.parse::<u32>() else {
                return vec![format!("case name {name}")];
            };
            let to_mem = what == "mem";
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
            let n = by.parse::<u8>().unwrap_or(p.regs[1] as u8);
            let f0 = word(&p.mem, IN).unwrap_or(0);
            let (r, hf) = native_rotate(op, bytes, x & mask, n, f0);
            let got = if to_mem {
                word(&c.mem, DATA + 0x1f8).unwrap_or(0)
            } else {
                c.regs[2]
            };
            want(&mut bad, "result", got, (x & !mask) | r);
            let defined = match n & 31 {
                0 | 1 => CF | PF | ZF | SF | OF,
                _ => CF | PF | ZF | SF,
            };
            want(&mut bad, "flags (defined)", c.flags & defined, hf & defined);
            bad
        },
    );
}

#[test]
fn tc_ops2_rotate_cl() {
    rotates("tc_ops2_rotate_cl", &[("rol", None), ("ror", None)]);
}

/// rcl and rcr by cl; rcl by an immediate, each side of every width's own wrap (the width, the
/// width + 1 that changes nothing, the width + 2), and rcr by three.
#[test]
fn tc_ops2_rotate_carry() {
    let mut forms = vec![("rcl", None), ("rcr", None)];
    forms.extend([1, 2, 7, 8, 9, 10, 16, 17, 18, 31, 32, 33].map(|n| ("rcl", Some(n))));
    forms.extend([1, 9, 31].map(|n| ("rcr", Some(n))));
    rotates("tc_ops2_rotate_carry", &forms);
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
