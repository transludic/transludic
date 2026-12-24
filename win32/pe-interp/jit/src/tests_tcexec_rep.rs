//! tc's `rep movs` and `rep stos` (ir::Op::RepStr, runtime `tcir_rep_movs`/`tcir_rep_stos`).
//! The interpreter shares the general runtime path, so what they must do is held
//! to a model of the Intel SDM's here (vol. 2B MOVS, STOS, REP), and what they do beyond
//! registers and memory (noting copied code, runtime code_copy.rs) to calls through the copy.
//! And `repe`/`repne` `cmps` and `scas` (front.rs End::Rep, a loop in the compiled code), held
//! to a model of the SDM's CMPS, SCAS and REPE/REPNE and to values worked out by hand.

use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::{Context, Flags, FuncFn};

use crate::tests_exec::{Asm, case};
use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{
    DATA, DATA_LEN, Fun, Hooks, STACK, check_hooked, check_hooked_ran, fun,
};
use crate::{front, ir};

/// `Out::regs`' order.
const EAX: usize = 0;
const ECX: usize = 1;
const EDX: usize = 2;
const EBX: usize = 3;
const ESI: usize = 4;
const EDI: usize = 5;
const EBP: usize = 7;

fn get(m: &[u8], a: u32, size: u32) -> u32 {
    let o = (a - DATA) as usize;
    (0..size as usize).fold(0, |v, n| v | (m[o + n] as u32) << (8 * n))
}

fn put(m: &mut [u8], a: u32, size: u32, v: u32) {
    let o = (a - DATA) as usize;
    for n in 0..size as usize {
        m[o + n] = (v >> (8 * n)) as u8;
    }
}

type Rep = fn(&mut CodeAssembler) -> Result<(), IcedError>;

/// Counts 0 to 9, up and down, source and destination apart and overlapping by less than and
/// by whole elements both ways (a smear or a move, as the element loop gives), repne as rep.
/// Around it: a load from the destination before and after, a register set just before, and a
/// compare whose carry is read after.
#[test]
fn tc_rep_bulk() {
    let forms: [(&str, u32, bool, Rep); 8] = [
        ("rep movsb", 1, true, |a| a.rep().movsb()),
        ("rep movsw", 2, true, |a| a.rep().movsw()),
        ("rep movsd", 4, true, |a| a.rep().movsd()),
        ("repne movsd", 4, true, |a| a.repne().movsd()),
        ("rep stosb", 1, false, |a| a.rep().stosb()),
        ("rep stosw", 2, false, |a| a.rep().stosw()),
        ("rep stosd", 4, false, |a| a.rep().stosd()),
        ("repne stosb", 1, false, |a| a.repne().stosb()),
    ];
    const DELTA: [i32; 8] = [0x40, 1, 2, 4, -1, -2, -4, 0];
    for (what, size, movs, rep) in forms {
        for down in [false, true] {
            let (name, body): (String, Asm) = case(format!("{what}, df {down}"), move |a| {
                a.mov(ebp, dword_ptr(ebx))?;
                a.lea(eax, dword_ptr(edx + 0x1234_5678))?;
                a.cmp(edx, 0x4000_0000)?;
                if down {
                    a.std()?;
                }
                rep(a)?;
                if down {
                    a.cld()?;
                }
                a.setb(byte_ptr(DATA + 0x1f0))?;
                a.mov(edx, dword_ptr(ebx))?;
                a.ret()
            });
            // Each run's memory, esi, edi, ecx and edx at the start.
            let pre: Mutex<BTreeMap<usize, (Vec<u8>, [u32; 4])>> = Mutex::new(BTreeMap::new());
            let prep = |k: usize, ctx: &mut Context| {
                for n in 0..DATA_LEN {
                    let v = (k as u32 * 29 + n * 13) as u8;
                    ctx.memory.write::<u8>(DATA + n, v);
                }
                let r = &mut ctx.cpu.regs;
                r.ecx = k as u32 % 10;
                r.esi = DATA + 0x80;
                r.edi = r.esi.wrapping_add_signed(DELTA[k / 10]);
                r.ebx = r.edi;
                let regs = [r.esi, r.edi, r.ecx, r.edx];
                let m = (0..DATA_LEN).map(|n| ctx.memory.read::<u8>(DATA + n));
                pre.lock().unwrap().insert(k, (m.collect(), regs));
            };
            let oracle = |_: &str, k: usize, c: &_, i: &_| {
                let (mut m, [si0, di0, cx0, dx0]) = pre.lock().unwrap()[&k].clone();
                let was = get(&m, di0, 4);
                let ax0 = dx0.wrapping_add(0x1234_5678);
                let step = if down { size.wrapping_neg() } else { size };
                for n in 0..cx0 {
                    let v = if movs {
                        get(&m, si0.wrapping_add(n.wrapping_mul(step)), size)
                    } else {
                        ax0
                    };
                    put(&mut m, di0.wrapping_add(n.wrapping_mul(step)), size, v);
                }
                put(&mut m, DATA + 0x1f0, 1, (dx0 < 0x4000_0000) as u32);
                let end = cx0.wrapping_mul(step);
                let want = [
                    (EAX, ax0),
                    (ECX, 0),
                    (EDX, get(&m, di0, 4)),
                    (ESI, if movs { si0.wrapping_add(end) } else { si0 }),
                    (EDI, di0.wrapping_add(end)),
                    (EBP, was),
                ];
                let mut bad = Vec::new();
                for (who, o) in [("compiled", c), ("interp", i)] {
                    let o: &crate::tests_tcexec_fns::Out = o;
                    for (r, v) in want {
                        if o.regs[r] != v {
                            bad.push(format!("{who}: reg {r} {:#x}, want {v:#x}", o.regs[r]));
                        }
                    }
                    if o.mem[..DATA_LEN as usize] != m[..] {
                        bad.push(format!("{who}: memory"));
                    }
                }
                bad
            };
            let hooks = Hooks {
                prep: &prep,
                oracle: &oracle,
            };
            check_hooked(
                "tc_rep_bulk",
                vec![fun(&name, body, vec![])],
                10 * DELTA.len(),
                &hooks,
            );
        }
    }
}

/// A word copy followed by a byte tail uses the updated indices and
/// copies from the state left by the first instruction, even on overlap.
#[test]
fn tc_rep_movs_tail() {
    let (name, body) = case("dynamic movsd + movsb", |a| {
        a.mov(edx, ecx)?;
        a.shr(ecx, 2)?;
        a.rep().movsd()?;
        a.mov(ecx, edx)?;
        a.and(ecx, 3)?;
        a.rep().movsb()?;
        a.ret()
    });
    let src = DATA + 0x83;
    let dst = |k: usize| src.wrapping_add_signed([-3, -1, 0, 1, 3, 4, 32][k / 16]);
    let initial = |i: usize| (i * 37 + 13) as u8;
    let prep = |k: usize, ctx: &mut Context| {
        for i in 0..DATA_LEN {
            ctx.memory.write::<u8>(DATA + i, initial(i as usize));
        }
        ctx.cpu.regs.esi = src;
        ctx.cpu.regs.edi = dst(k);
        ctx.cpu.regs.ecx = (k % 16) as u32;
    };
    let oracle = |_: &str, k: usize, c: &crate::tests_tcexec_fns::Out, _: &_| {
        let mut mem: Vec<u8> = (0..DATA_LEN as usize).map(initial).collect();
        let n = (k % 16) as u32;
        let mut off = 0;
        while off < n {
            let width = if n - off >= 4 { 4 } else { 1 };
            let v = get(&mem, src + off, width);
            put(&mut mem, dst(k) + off, width, v);
            off += width;
        }
        assert_eq!(&c.mem[..DATA_LEN as usize], &mem);
        assert_eq!(c.regs[ESI], src + n);
        assert_eq!(c.regs[EDI], dst(k) + n);
        assert_eq!(c.regs[ECX], 0);
        Vec::new()
    };
    crate::tests_tcexec_fns::check_ir(
        "tc_rep_movs_tail",
        vec![fun(&name, body, vec![])],
        7 * 16,
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
        false,
        |ll| {
            let between = ll.split("call void @tcir_rep_movs(").nth(1).unwrap();
            // ECX, ESI, EDI and the flags produced by AND.
            assert_eq!(between.matches("store i32 ").count(), 4);
        },
    );
}

/// The fixed-size copy must also work with unaligned addresses. Positive
/// overlap smears each newly produced element into the next source.
#[test]
fn tc_rep_movsd_short() {
    use crate::tests_tcexec_fns::check_ir;

    for (count, down) in (1..=17).map(|n| (n, false)).chain([(7, true), (8, true)]) {
        let (name, body) = case(format!("rep movsd {count} df {down}"), move |a| {
            a.mov(ecx, count)?;
            if down {
                a.std()?;
            }
            a.rep().movsd()?;
            a.cld()?;
            a.ret()
        });
        let deltas = [96, 4, 2, 1, 0, -1, -2, -4, -96];
        let initial = |i: usize| (i * 13 + 7) as u8;
        let src = DATA + 0xc1;
        let dst = |i: usize| src.wrapping_add_signed(deltas[i]);
        let prep = |k: usize, ctx: &mut Context| {
            for i in 0..DATA_LEN {
                ctx.memory.write::<u8>(DATA + i, initial(i as usize));
            }
            ctx.cpu.regs.esi = src;
            ctx.cpu.regs.edi = dst(k);
            ctx.cpu.regs.ecx = 0;
        };
        let oracle = |_: &str, k: usize, c: &crate::tests_tcexec_fns::Out, _: &_| {
            let mut mem: Vec<u8> = (0..DATA_LEN as usize).map(initial).collect();
            let step = if down { -4 } else { 4 };
            for n in 0..count {
                let v = get(&mem, src.wrapping_add_signed(n * step), 4);
                put(&mut mem, dst(k).wrapping_add_signed(n * step), 4, v);
            }
            assert_eq!(&c.mem[..DATA_LEN as usize], &mem);
            assert_eq!(c.regs[ESI], src.wrapping_add_signed(count * step));
            assert_eq!(c.regs[EDI], dst(k).wrapping_add_signed(count * step));
            assert_eq!(c.regs[ECX], 0);
            Vec::new()
        };
        check_ir(
            "tc_rep_movsd_short",
            vec![fun(&name, body, vec![])],
            deltas.len(),
            &Hooks {
                prep: &prep,
                oracle: &oracle,
            },
            false,
            |ll| {
                assert_eq!(ll.contains("call void @tcir_rep_movs("), count > 16);
                assert_eq!(
                    ll.contains(&format!("call void @tcir_movsd_{count}(ptr %st)")),
                    count <= 16
                );
            },
        );
    }
}

/// The same register can be overwritten across a call. Its previous
/// value is a size hint only. Exercise a hit, a miss and a zero count.
#[test]
fn tc_rep_movsd_count_hint() {
    use crate::tests_tcexec_fns::{CODE, SPAN, check_ir};
    for count in [7, 8] {
        let (name, body) = case("repeat copy length after a call", move |a| {
            a.mov(ebx, count)?;
            a.mov(ecx, ebx)?;
            a.rep().movsd()?;
            a.call((CODE + SPAN) as u64)?;
            a.mov(ecx, ebx)?;
            a.rep().movsd()?;
            a.ret()
        });
        let (_, callee) = case("change saved count", |a| {
            a.mov(ebx, edx)?;
            a.ret()
        });
        check_ir(
            "tc_rep_movsd_count_hint",
            vec![fun(&name, body, vec![callee])],
            3,
            &Hooks {
                prep: &|k, ctx| {
                    ctx.cpu.regs.edx = [count as u32, 9, 0][k];
                    ctx.cpu.regs.esi = DATA;
                    ctx.cpu.regs.edi = DATA + 128;
                },
                ..Hooks::none()
            },
            false,
            |ll| {
                let pattern = format!("call void @tcir_movsd_{count}(");
                assert_eq!(ll.matches(&pattern).count(), 2);
            },
        );
    }
}

/// tc's coverage columns: a rep movs or rep stos is one helper call, whatever it copies, in the
/// block it is in; a repe cmps stays a loop, with no helper.
///   0x1000: rep movsd / rep stosb / ret
#[test]
fn tc_rep_bulk_columns() {
    let count = |code: &[u8]| {
        let code = tc_blocks(&[(0x1000, code)]);
        let refs: Vec<(u32, &[iced_x86::Instruction])> =
            code.iter().map(|(p, v)| (*p, &v[..])).collect();
        let (r, st) = front::tcfn::lower(&front::tcfn::form(0x1000, &refs).expect("formed"));
        ir::verify(&r).unwrap();
        assert_eq!(st.fallbacks, 0);
        let h = r.helper_ops();
        (h.helpers, h.steps, r.blocks.len())
    };
    let plain = count(&[0xc3]).2;
    assert_eq!(count(&[0xf3, 0xa5, 0xf3, 0xaa, 0xc3]), (2, 0, plain));
    assert_eq!(count(&[0xf3, 0xa6, 0xc3]).0, 0);
}

// ---- Code copied out of the program and run from the copy (runtime code_copy.rs).

pub(crate) const CHILD: &str = "TC_REP_CHILD";

/// Test `name` (its full path) again in a process of its own, with `mode` (`CHILD`): what it wrote and whether
/// it passed.
fn child(name: &str, mode: &str) -> (bool, String) {
    let me = std::env::current_exe().expect("the test program");
    let out = std::process::Command::new(me)
        .args([name, "--exact"])
        .env(CHILD, mode)
        .output()
        .expect("the test program again");
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let ok = out.status.success() && text.contains("1 passed");
    (ok, text + &String::from_utf8_lossy(&out.stderr))
}

/// The translated function, and code that is none.
const SRC: u32 = 0xD_0000;
const OTHER: u32 = 0xD_0100;
/// mov eax, imm32; ret, padded to two dwords.
const fn returns(v: u8) -> [u8; 8] {
    [0xb8, v, 0x11, 0, 0, 0xc3, 0xcc, 0xcc]
}

/// Calls of `routine`.
static TRANSLATED: AtomicU32 = AtomicU32::new(0);

/// The translation of the bytes at SRC.
fn routine(ctx: &mut Context, entry: u32) -> u32 {
    assert_eq!(entry, SRC, "entered at");
    TRANSLATED.fetch_add(1, Ordering::Relaxed);
    ctx.cpu.regs.eax = 0x1111;
    ctx.pop32()
}

static FUNCS: [(u32, FuncFn); 1] = [(SRC, routine)];

/// A function copied with `rep movs` and called at the copy: its translation runs, once per
/// call. Patched after the copy (issue 58), or with other code copied over it (issue 905), the
/// bytes there run instead. A process of its own: the records are the program's.
#[test]
fn tc_rep_movs_code_copy() {
    if std::env::var_os(CHILD).is_none() {
        let (ok, text) = child("tests_tcexec_rep::tc_rep_movs_code_copy", "1");
        assert!(ok, "{text}");
        return;
    }
    let copy = |a: &mut CodeAssembler, from: u32| {
        a.mov(esi, from)?;
        a.mov(edi, ebp)?;
        a.mov(ecx, 2)?;
        a.rep().movsd()
    };
    // (name, body, eax, edx (None: not looked at), the translation's runs)
    let cases: Vec<((String, Asm), u32, Option<u32>, u32)> = vec![
        (
            case("the copy", move |a| {
                copy(a, SRC)?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1111,
            None,
            1,
        ),
        (
            case("byte by byte, called twice", move |a| {
                a.mov(esi, SRC)?;
                a.mov(edi, ebp)?;
                a.mov(ecx, 8)?;
                a.rep().movsb()?;
                a.call(ebp)?;
                a.mov(edx, eax)?;
                a.xor(eax, eax)?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1111,
            Some(0x1111),
            2,
        ),
        (
            case("patched", move |a| {
                copy(a, SRC)?;
                a.mov(byte_ptr(ebp + 1), 0x22)?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1122,
            None,
            0,
        ),
        (
            case("vector copy overwritten from a data page", move |a| {
                a.mov(esi, SRC)?;
                a.mov(edi, ebp)?;
                a.mov(ecx, 4)?;
                a.rep().movsd()?;
                a.call(ebp)?;
                a.mov(edx, eax)?;
                a.mov(esi, DATA)?;
                a.mov(edi, ebp)?;
                a.mov(ecx, 4)?;
                a.rep().movsd()?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1144,
            Some(0x1111),
            1,
        ),
        (
            case(
                "one immediate byte overwritten from a data page",
                move |a| {
                    copy(a, SRC)?;
                    a.call(ebp)?;
                    a.mov(edx, eax)?;
                    a.mov(esi, DATA + 1)?;
                    a.lea(edi, dword_ptr(ebp + 1))?;
                    a.mov(ecx, 1)?;
                    a.rep().movsb()?;
                    a.call(ebp)?;
                    a.ret()
                },
            ),
            0x1144,
            Some(0x1111),
            1,
        ),
        (
            case("first dword overwritten from a data page", move |a| {
                copy(a, SRC)?;
                a.call(ebp)?;
                a.mov(edx, eax)?;
                a.mov(esi, DATA)?;
                a.mov(edi, ebp)?;
                a.mov(ecx, 1)?;
                a.rep().movsd()?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1144,
            Some(0x1111),
            1,
        ),
        (
            case("copied over", move |a| {
                copy(a, SRC)?;
                a.call(ebp)?;
                a.mov(edx, eax)?;
                copy(a, OTHER)?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1133,
            Some(0x1111),
            1,
        ),
    ];
    for (n, ((name, body), eax_want, edx_want, runs)) in cases.into_iter().enumerate() {
        let prep = |k: usize, ctx: &mut Context| {
            for (at, code) in [
                (SRC, returns(0x11)),
                (OTHER, returns(0x33)),
                (DATA, returns(0x44)),
            ] {
                for (o, b) in code.iter().enumerate() {
                    ctx.memory.write::<u8>(at + o as u32, *b);
                }
            }
            // Dispatch goes by the program's functions; each run copies to its own place, as
            // the records and what dispatch remembers of an address outlast it.
            ctx.funcs = &FUNCS;
            ctx.cpu.regs.ebp = 0xD_8000 + 0x1000 * n as u32 + 0x40 * k as u32;
        };
        let oracle = |_: &str, _: usize, c: &crate::tests_tcexec_fns::Out, _: &_| {
            let mut bad = Vec::new();
            if c.regs[EAX] != eax_want {
                bad.push(format!("eax {:#x}, want {eax_want:#x}", c.regs[EAX]));
            }
            if edx_want.is_some_and(|w| c.regs[EDX] != w) {
                bad.push(format!("edx {:#x}, want {edx_want:x?}", c.regs[EDX]));
            }
            let got = TRANSLATED.swap(0, Ordering::Relaxed);
            if got != runs {
                bad.push(format!("the translation ran {got} times, want {runs}"));
            }
            bad
        };
        let hooks = Hooks {
            prep: &prep,
            oracle: &oracle,
        };
        check_hooked(
            "tc_rep_movs_code_copy",
            vec![fun(&name, body, vec![])],
            8,
            &hooks,
        );
    }
}

// ---- A guest fault part way.

unsafe extern "C" {
    pub(crate) fn mprotect(a: *mut c_void, len: usize, prot: c_int) -> c_int;
    pub(crate) fn signal(n: c_int, f: usize) -> usize;
    fn write(fd: c_int, p: *const c_void, n: usize) -> isize;
    fn _exit(code: c_int) -> !;
}
pub(crate) const SIGSEGV: c_int = 11;
pub(crate) const PROT_READ: c_int = 1;

pub(crate) static FAULTING: AtomicPtr<Context> = AtomicPtr::new(std::ptr::null_mut());
pub(crate) static FAULT_DST: AtomicPtr<u8> = AtomicPtr::new(std::ptr::null_mut());

/// The registers the runtime CPU has at the fault, which a crash report shows; the process ends.
pub(crate) extern "C" fn on_segv(_: c_int) {
    let cpu = unsafe { &(*FAULTING.load(Ordering::Relaxed)).cpu };
    let r = &cpu.regs;
    let df = cpu.flags.contains(Flags::DF);
    // The protected page is still readable. Compare even a partially
    // written prefix with the original runtime, whatever order it used.
    let dst = FAULT_DST.load(Ordering::Relaxed);
    let bytes: [u8; 32] = std::array::from_fn(|i| unsafe { dst.add(i).read_volatile() });
    let at = unsafe { (*FAULTING.load(Ordering::Relaxed)).memory.base_ptr() } as usize;
    // EDI from the start of the destination.
    let past = (at + r.edi as usize).wrapping_sub(dst as usize) as isize;
    let s = format!(
        "\nFAULT esi {:#x} edi {:#x} ecx {} eax {:#x} edx {:#x} ebx {:#x} ebp {:#x} esp {:#x} df {df} past {past} bytes {bytes:02x?}\n",
        r.esi, r.edi, r.ecx, r.eax, r.edx, r.ebx, r.ebp, r.esp
    );
    unsafe {
        write(1, s.as_ptr() as *const c_void, s.len());
        _exit(7)
    }
}

/// The FAULT line of `test` run again as `mode`.
pub(crate) fn fault_line(test: &str, mode: &str) -> String {
    let (_, text) = child(test, mode);
    let line = text.lines().find(|l| l.starts_with("FAULT"));
    line.unwrap_or_else(|| panic!("{mode}: no fault: {text}"))
        .to_string()
}

/// `rep movsd` into a read-only page, across a page, within it or down (the element loop): at the
/// fault the runtime CPU is as Rust mode's call leaves it, every register the function had
/// changed before included. Each in a process of its own, which the fault ends.
#[test]
fn tc_rep_movs_fault() {
    const NAME: &str = "tests_tcexec_rep::tc_rep_movs_fault";
    let Ok(mode) = std::env::var(CHILD) else {
        for (way, count, done) in [
            ("up", 8, 0),
            ("within", 8, 0),
            ("partial", 7, 0),
            ("down", 8, 3),
            ("tail", 8, 0),
        ] {
            let at = |who: &str| fault_line(NAME, &format!("{who} {way}"));
            let (rust, ir) = (at("rust"), at("ir"));
            assert_eq!(ir, rust, "{way}");
            // The bulk copy counts at its end; the loop has counted the elements it stored. Only
            // in the debug build: the release build may keep the element loop's ecx in a register
            // and store it once at the end (rep32 owes the fault handler no earlier store), as Rust
            // mode and the IR alike (the equality above). Issue 2769.
            if cfg!(debug_assertions) {
                assert!(rust.contains(&format!("ecx {} ", count - done)), "{rust}");
            }
            assert!(rust.contains(&format!("df {}", way == "down")), "{rust}");
        }
        return;
    };
    fault_in(NAME, mode);
}

/// `rep movsb` of 5 bytes, a count the translator doesn't see (tcir_rep_movs then makes one short
/// move): nothing was stored, so the registers are as before the instruction (Intel SDM vol. 2B
/// REP: ECX, ESI and EDI at a fault are those before the iteration that faults).
#[test]
fn tc_rep_movsb_short_fault() {
    const NAME: &str = "tests_tcexec_rep::tc_rep_movsb_short_fault";
    let Ok(mode) = std::env::var(CHILD) else {
        let (rust, ir) = (fault_line(NAME, "rust short"), fault_line(NAME, "ir short"));
        assert_eq!(ir, rust);
        let start = format!("FAULT esi {:#x} edi ", DATA + 0x80);
        assert!(ir.starts_with(&start), "{ir}");
        let end = format!(" past 0 bytes {:02x?}", [0xccu8; 32]);
        assert!(ir.contains(" ecx 5 ") && ir.ends_with(&end), "{ir}");
        return;
    };
    fault_in(NAME, mode);
}

/// The process that faults (`CHILD`'s mode) in `name`.
fn fault_in(name: &str, mode: String) {
    let down = mode.ends_with("down");
    let short = mode.ends_with("short");
    let tail = mode.ends_with("tail");
    let (count, size) = if short {
        (5, 1)
    } else if mode.ends_with("partial") {
        (7, 4)
    } else {
        (8, 4)
    };
    let prep = |_: usize, ctx: &mut Context| {
        const PAGE: usize = 4096;
        let base = ctx.memory.base_ptr() as usize;
        let host = (base + 0xD_4000).next_multiple_of(PAGE);
        let page = (host - base) as u32;
        let r = &mut ctx.cpu.regs;
        r.ecx = count;
        r.esi = DATA + 0x80;
        if short {
            r.edx = count;
        }
        // Two elements short of the page going up; three past it going down.
        r.edi = if down {
            page + 0x1008
        } else if short || mode.ends_with("within") || mode.ends_with("partial") {
            page + 0x80
        } else {
            page - 8
        };
        let dst = if down { r.edi - 28 } else { r.edi };
        let src = if down { r.esi - 28 } else { r.esi };
        for i in 0..32 {
            ctx.memory.write::<u8>(src + i, i as u8);
            ctx.memory.write::<u8>(dst + i, 0xcc);
        }
        FAULT_DST.store(
            ctx.memory.base_ptr().wrapping_add(dst as usize),
            Ordering::Relaxed,
        );
        assert_eq!(
            unsafe { mprotect(host as *mut c_void, PAGE, PROT_READ) },
            0,
            "mprotect"
        );
        FAULTING.store(ctx, Ordering::Relaxed);
        unsafe { signal(SIGSEGV, on_segv as *const () as usize) };
        if mode.starts_with("rust") {
            // The body's instructions before the rep, then what tc's Rust calls.
            let r = &mut ctx.cpu.regs;
            r.eax = r.edx.wrapping_add(0x77);
            r.ebx = 0x5eed;
            ctx.cpu.flags.set(Flags::DF, down);
            let ds_sel = ctx.cpu.regs.ds;
            if tail {
                // Finish a first copy in the writable prefix, then
                // change one register before the faulting instruction.
                ctx.cpu.regs.ecx = 1;
                ctx.rep_movs32(size, ds_sel);
                ctx.cpu.regs.ebx = 0xf00d;
                ctx.cpu.regs.ecx = count;
            }
            ctx.rep_movs32(size, ds_sel);
        }
    };
    let (case_name, body) = case(mode.clone(), move |a| {
        a.lea(eax, dword_ptr(edx + 0x77))?;
        a.mov(ebx, 0x5eed)?;
        if short {
            a.mov(ecx, edx)?;
            a.rep().movsb()?;
            return a.ret();
        }
        if tail {
            a.mov(ecx, 1)?;
            a.rep().movsd()?;
            a.mov(ebx, 0xf00d)?;
        }
        a.mov(ecx, count)?;
        if down {
            a.std()?;
        }
        a.rep().movsd()?;
        a.ret()
    });
    let hooks = Hooks {
        prep: &prep,
        oracle: &|_, _, _, _| Vec::new(),
    };
    check_hooked(name, vec![fun(&case_name, body, vec![])], 1, &hooks);
    panic!("no fault (stack {STACK:#x})");
}

/// The tracked flags (CF PF ZF SF OF) of `a - b` on `size` bytes (Intel SDM vol. 2B CMP, SUB).
fn sub_flags(a: u32, b: u32, size: u32) -> u32 {
    let bits = size * 8;
    let mask = if bits == 32 { !0 } else { (1 << bits) - 1 };
    let (a, b) = (a & mask, b & mask);
    let r = a.wrapping_sub(b) & mask;
    let sign = 1 << (bits - 1);
    let mut f = 0;
    if a < b {
        f |= 1;
    }
    if (r as u8).count_ones() % 2 == 0 {
        f |= 4;
    }
    if r == 0 {
        f |= 0x40;
    }
    if r & sign != 0 {
        f |= 0x80;
    }
    if (a ^ b) & (a ^ r) & sign != 0 {
        f |= 0x800;
    }
    f
}

/// The setcc results the cases store after the instruction, from the tracked flags: b, z, s, o,
/// p, l, be, le.
fn conditions(f: u32) -> [u8; 8] {
    let (cf, pf, zf) = (f & 1 != 0, f & 4 != 0, f & 0x40 != 0);
    let (sf, of) = (f & 0x80 != 0, f & 0x800 != 0);
    [cf, zf, sf, of, pf, sf != of, cf || zf, zf || sf != of].map(|c| c as u8)
}

/// REPE/REPNE CMPS/SCAS as the SDM's operation sections give them (vol. 2B CMPS, SCAS and
/// REP/REPE/REPNE): while ecx isn't 0, compare, step by the size (down with DF), ecx - 1, and
/// stop if ZF isn't the prefix's. A count of 0 compares nothing and leaves the flags.
/// Returns esi, edi, ecx, the flags and how it ended (0: no iteration, 1: stopped by ZF with
/// the count not yet 0, 2: the count ran out).
#[allow(clippy::too_many_arguments)]
fn compare_model(
    m: &[u8],
    (mut src, mut dst, mut count): (u32, u32, u32),
    acc: u32,
    mut flags: u32,
    size: u32,
    down: bool,
    repe: bool,
    scas: bool,
) -> (u32, u32, u32, u32, usize) {
    let step = if down { size.wrapping_neg() } else { size };
    let mut how = 0;
    while count != 0 {
        let a = if scas { acc } else { get(m, src, size) };
        flags = sub_flags(a, get(m, dst, size), size);
        if !scas {
            src = src.wrapping_add(step);
        }
        dst = dst.wrapping_add(step);
        count -= 1;
        how = 2;
        if (flags & 0x40 != 0) != repe {
            how = if count != 0 { 1 } else { 2 };
            break;
        }
    }
    (src, dst, count, flags, how)
}

const ARITH: u32 = 0x8c5;
/// The arrays of the compare cases, 8 elements of up to 4 bytes each: A; B, equal to A but at
/// one element; C, different from A but at one element; D, the accumulator's value but at one
/// element; E, other values than the accumulator's but at one element.
const ARRAYS: [u32; 5] = [0x40, 0x60, 0x80, 0xa0, 0xc0];
/// Where the cases store their setcc results.
const CONDS: u32 = 0x1f0;

type Form = (&'static str, u32, bool, bool, Rep);

fn compare_forms() -> [Form; 12] {
    [
        ("repe cmpsb", 1, true, false, |a| a.repe().cmpsb()),
        ("repe cmpsw", 2, true, false, |a| a.repe().cmpsw()),
        ("repe cmpsd", 4, true, false, |a| a.repe().cmpsd()),
        ("repne cmpsb", 1, false, false, |a| a.repne().cmpsb()),
        ("repne cmpsw", 2, false, false, |a| a.repne().cmpsw()),
        ("repne cmpsd", 4, false, false, |a| a.repne().cmpsd()),
        ("repe scasb", 1, true, true, |a| a.repe().scasb()),
        ("repe scasw", 2, true, true, |a| a.repe().scasw()),
        ("repe scasd", 4, true, true, |a| a.repe().scasd()),
        ("repne scasb", 1, false, true, |a| a.repne().scasb()),
        ("repne scasw", 2, false, true, |a| a.repne().scasw()),
        ("repne scasd", 4, false, true, |a| a.repne().scasd()),
    ]
}

/// What follows a repeated compare before the conditions are read: nothing (they read its
/// flags), a compare that replaces every flag (its own are dead on the way out), or an inc,
/// which keeps its CF and replaces the rest.
#[derive(Clone, Copy, PartialEq, Eq)]
enum After {
    Read,
    Dead,
    Carry,
}

/// A compare case: the pointers set, flags from a compare of edx, the instruction, `after`,
/// then every kind of condition read from the flags (also what the function leaves for its
/// caller).
fn compare_case(form: Form, down: bool, after: After) -> (String, Asm) {
    let (what, size, repe, scas, rep) = form;
    let tail = ["", ", flags dead", ", carry kept"][after as usize];
    let first = if down { 7 * size } else { 0 };
    let other = match (scas, repe) {
        (false, true) => ARRAYS[1],
        (false, false) => ARRAYS[2],
        (true, true) => ARRAYS[3],
        (true, false) => ARRAYS[4],
    };
    case(format!("{what}, df {down}{tail}"), move |a| {
        a.mov(esi, (DATA + ARRAYS[0] + first) as i32)?;
        a.mov(edi, (DATA + other + first) as i32)?;
        a.cmp(edx, 0x4000_0000)?;
        if down {
            a.std()?;
        }
        rep(a)?;
        match after {
            After::Read => {}
            After::Dead => a.cmp(ebx, ebx)?,
            After::Carry => a.inc(ebx)?,
        }
        a.setb(byte_ptr(DATA + CONDS))?;
        a.setz(byte_ptr(DATA + CONDS + 1))?;
        a.sets(byte_ptr(DATA + CONDS + 2))?;
        a.seto(byte_ptr(DATA + CONDS + 3))?;
        a.setp(byte_ptr(DATA + CONDS + 4))?;
        a.setl(byte_ptr(DATA + CONDS + 5))?;
        a.setbe(byte_ptr(DATA + CONDS + 6))?;
        a.setle(byte_ptr(DATA + CONDS + 7))?;
        if down {
            a.cld()?;
        }
        a.ret()
    })
}

/// Every width, prefix, instruction and direction: counts 0 to 8 over 8 elements, the element
/// that ends the scan at each place and nowhere (the count runs out), differences of every sign
/// and carry, flags from before the instruction (kept when the count is 0), and all of esi,
/// edi, ecx, the flags left for the caller and the conditions read after it against the
/// model, for the compiled code and the interpreter alike. Each form must end all three ways.
#[test]
fn tc_rep_compare() {
    for form in compare_forms() {
        for down in [false, true] {
            compare_grid(form, down, After::Read, false);
        }
    }
}

/// The same grid with the instruction's flags not read after it, or only its CF: the edges out
/// of the block then carry a part of the flags word, or none of it (a memcmp whose result is
/// only its pointers, or an sbb after it).
#[test]
fn tc_rep_compare_flags_unread() {
    for form in compare_forms() {
        for (down, after) in [(false, After::Dead), (true, After::Carry)] {
            compare_grid(form, down, after, false);
        }
    }
    let forms = compare_forms();
    for form in [forms[0], forms[10]] {
        for (down, after) in [(true, After::Dead), (false, After::Carry)] {
            compare_grid(form, down, after, false);
        }
    }
}

/// The counted build (TC_IR_COUNT) keeps the loop through the head's test of ecx: the grid's
/// states in which that head runs once (see `compare_grid`), and the instructions counted are
/// the interpreter's steps.
#[test]
fn tc_rep_compare_counted() {
    let forms = compare_forms();
    for (form, down) in [
        (forms[0], false),
        (forms[4], true),
        (forms[8], false),
        (forms[9], true),
    ] {
        compare_grid(form, down, After::Read, true);
    }
}

/// One form and direction of `tc_rep_compare`'s grid, in the counted build or not.
fn compare_grid(form: Form, down: bool, after: After, counted: bool) {
    // Flags of every kind before the instruction: equal; borrow; negative; overflow alone.
    const EDX_IN: [u32; 4] = [0x4000_0000, 0x3fff_ffff, 0xc000_0000, 0x8000_0001];
    const EBX_IN: [u32; 4] = [0x7fff_ffff, 0xffff_ffff, 0, 0x1234_56fe];
    const ACC: [u32; 4] = [0, 0x80ff_7f01, 0x1234_5678, 0xffff_ffff];
    let (what, size, repe, scas, _) = form;
    let bits = size * 8;
    let mask = if bits == 32 { !0 } else { (1u32 << bits) - 1 };
    let (name, body) = compare_case(form, down, after);
    // Each run's memory and esi, edi (as the case sets them), ecx, eax and edx.
    let pre: Mutex<BTreeMap<usize, (Vec<u8>, [u32; 4])>> = Mutex::new(BTreeMap::new());
    let ends = Mutex::new([0u32; 3]);
    // The counted build counts the block's head every time it runs, and the interpreter the
    // whole instruction once, so their counts agree only when the head runs once (reported to
    // the coordinator, 2026-12-23): its grid keeps the states with a count of 0 and those that
    // stop at the first pair.
    let first = if down { 7 } else { 0 };
    let once: Vec<usize> = (0..9 * 9 * 4)
        .filter(|s| s % 9 == 0 || s / 9 % 9 == first)
        .collect();
    let state = |k: usize| if counted { once[k % once.len()] } else { k };
    let prep = |k: usize, ctx: &mut Context| {
        let s = state(k);
        let (count, at, v) = (s as u32 % 9, s as u32 / 9 % 9, s / 81);
        let acc = ACC[v];
        // Never 0 on `size` bytes: 1, the sign bit, -1, the largest positive value.
        let delta =
            |j: u32| [1, 1 << (bits - 1), mask, (1 << (bits - 1)) - 1][(v + j as usize) % 4];
        let mut m: Vec<u8> = (0..DATA_LEN)
            .map(|n| (k as u32 * 29 + n * 13) as u8)
            .collect();
        for j in 0..8 {
            let a = get(&m, DATA + ARRAYS[0] + j * size, size);
            let (near, far) = (a.wrapping_add(delta(j)), acc.wrapping_add(delta(j)));
            let hit = j == at;
            for (n, x) in [
                (1, if hit { near } else { a }),
                (2, if hit { a } else { near }),
                (3, if hit { far } else { acc }),
                (4, if hit { acc } else { far }),
            ] {
                put(&mut m, DATA + ARRAYS[n] + j * size, size, x);
            }
        }
        for (n, &x) in m.iter().enumerate() {
            ctx.memory.write::<u8>(DATA + n as u32, x);
        }
        let r = &mut ctx.cpu.regs;
        (r.ecx, r.eax, r.edx) = (count, acc, EDX_IN[k % 4]);
        r.ebx = EBX_IN[k / 4 % 4];
        pre.lock()
            .unwrap()
            .insert(k, (m, [r.ecx, r.eax, r.edx, r.ebx]));
    };
    let oracle = |_: &str, k: usize, c: &_, i: &_| {
        let (m, [count0, acc0, edx0, ebx0]) = pre.lock().unwrap()[&k].clone();
        let first = if down { 7 * size } else { 0 };
        let other = match (scas, repe) {
            (false, true) => ARRAYS[1],
            (false, false) => ARRAYS[2],
            (true, true) => ARRAYS[3],
            (true, false) => ARRAYS[4],
        };
        let (src0, dst0) = (DATA + ARRAYS[0] + first, DATA + other + first);
        let before = sub_flags(edx0, 0x4000_0000, 4);
        let (src, dst, count, flags, how) = compare_model(
            &m,
            (src0, dst0, count0),
            acc0,
            before,
            size,
            down,
            repe,
            scas,
        );
        ends.lock().unwrap()[how] += 1;
        let (flags, ebx_out) = match after {
            After::Read => (flags, ebx0),
            After::Dead => (sub_flags(ebx0, ebx0, 4), ebx0),
            After::Carry => {
                // inc: the sum's ZF, SF and PF, OF from the largest positive value,
                // and CF as the compare left it.
                let sum = ebx0.wrapping_add(1);
                let of = if sum == 0x8000_0000 { 0x800 } else { 0 };
                (sub_flags(sum, 0, 4) & 0xc4 | of | flags & 1, sum)
            }
        };
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            let o: &crate::tests_tcexec_fns::Out = o;
            for (r, v) in [
                (ESI, src),
                (EDI, dst),
                (ECX, count),
                (EAX, acc0),
                (EDX, edx0),
                (EBX, ebx_out),
            ] {
                if o.regs[r] != v {
                    bad.push(format!("{who}: reg {r} {:#x}, want {v:#x}", o.regs[r]));
                }
            }
            if o.flags & ARITH != flags {
                bad.push(format!(
                    "{who}: flags {:#x}, want {flags:#x}",
                    o.flags & ARITH
                ));
            }
            let conds = &o.mem[CONDS as usize..CONDS as usize + 8];
            if conds != conditions(flags) {
                bad.push(format!("{who}: conditions {conds:?}, flags {flags:#x}"));
            }
            if o.mem[..CONDS as usize] != m[..CONDS as usize] {
                bad.push(format!("{who}: memory"));
            }
        }
        bad
    };
    let hooks = Hooks {
        prep: &prep,
        oracle: &oracle,
    };
    let ran = check_hooked_ran(
        "tc_rep_compare",
        vec![Fun {
            count: counted.then_some(0),
            ..fun(&name, body, vec![])
        }],
        9 * 9 * 4,
        &hooks,
    );
    // The harness skipped (no llvm-tools or cc on this host): nothing ended any way.
    if !ran {
        return;
    }
    let ends = *ends.lock().unwrap();
    assert!(
        ends.iter().all(|&n| n >= 16),
        "{what}, df {down}: ends {ends:?}"
    );
}

/// Values worked out by hand, not by the model: memcmp and strlen as VC 7.1 inlines them, a
/// scan down that finds nothing, a compare that runs out equal, and a count of 0.
#[test]
fn tc_rep_compare_known() {
    let text = |ctx: &mut Context, at: u32, s: &[u8]| {
        for (n, &b) in s.iter().enumerate() {
            ctx.memory.write::<u8>(DATA + at + n as u32, b);
        }
    };
    // (the case, its inputs, then esi, edi, ecx and the tracked flags it must leave).
    type Known = (
        (String, Asm),
        fn(&mut Context, &dyn Fn(&mut Context, u32, &[u8])),
        [u32; 4],
        Option<u32>,
    );
    let v: Vec<Known> = vec![
        (
            // "abcdX..." against "abcdY...", 8 bytes: the fifth pair differs, 3 left;
            // 0x58 - 0x59 = 0xff: borrow, negative, eight bits set (even parity), no overflow.
            // The flags before the instruction are none of these (8 - 1 = 7, three bits).
            case("memcmp differs", |a| {
                a.mov(esi, (DATA + 0x40) as i32)?;
                a.mov(edi, (DATA + 0x60) as i32)?;
                a.mov(ecx, 8)?;
                a.cmp(ecx, 1)?;
                a.repe().cmpsb()?;
                a.ret()
            }),
            |ctx, text| {
                text(ctx, 0x40, b"abcdXfgh");
                text(ctx, 0x60, b"abcdYfgh");
            },
            [DATA + 0x45, DATA + 0x65, 3, 0x85],
            None,
        ),
        (
            // Equal throughout: the count runs out on an equal pair (0: zero, even parity).
            // The flags before the instruction are those of 2 - 9 (borrow, negative, not zero).
            case("memcmp equal", |a| {
                a.mov(esi, (DATA + 0x40) as i32)?;
                a.mov(edi, (DATA + 0x60) as i32)?;
                a.mov(ecx, 2)?;
                a.cmp(ecx, 9)?;
                a.repe().cmpsd()?;
                a.ret()
            }),
            |ctx, text| {
                text(ctx, 0x40, b"abcdXfgh");
                text(ctx, 0x60, b"abcdXfgh");
            },
            [DATA + 0x48, DATA + 0x68, 0, 0x44],
            None,
        ),
        (
            // strlen("hello"): six bytes scanned from a count of -1, the last one equal to al.
            // The flags before the instruction are the or's (-1: negative, not zero).
            case("strlen", |a| {
                a.mov(edi, (DATA + 0x40) as i32)?;
                a.xor(eax, eax)?;
                a.or(ecx, -1)?;
                a.repne().scasb()?;
                a.ret()
            }),
            |ctx, text| text(ctx, 0x40, b"hello\0xy"),
            [DATA, DATA + 0x46, 0xffff_fff9, 0x44],
            Some(0),
        ),
        (
            // Down from the third dword, none equal to eax: the count runs out on
            // 0x8000_0000 - 1 = 0x7fff_ffff: overflow, low byte 0xff (even parity), no borrow.
            case("scan down, not found", |a| {
                a.mov(edi, (DATA + 0x48) as i32)?;
                a.mov(ecx, 3)?;
                a.mov(eax, 0x8000_0000u32 as i32)?;
                a.std()?;
                a.repne().scasd()?;
                a.cld()?;
                a.ret()
            }),
            |ctx, text| text(ctx, 0x40, &[1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0]),
            [DATA, DATA + 0x3c, 0, 0x804],
            Some(0x8000_0000),
        ),
        (
            // A count of 0: nothing compared, the flags of 1 - 2 (borrow, negative, 0xff) stay.
            case("count 0", |a| {
                a.mov(edi, (DATA + 0x40) as i32)?;
                a.mov(eax, 1)?;
                a.cmp(eax, 2)?;
                a.mov(ecx, 0)?;
                a.repe().scasw()?;
                a.ret()
            }),
            |_, _| {},
            [DATA, DATA + 0x40, 0, 0x85],
            Some(1),
        ),
        (
            // memcmp's result as VC 7.1 makes it: the fifth pair's borrow (0x58 - 0x59) into
            // sbb, which reads only CF: -1, with its own flags (borrow, negative, 0xff). The
            // flags before the instruction have no borrow (8 - 1).
            case("memcmp below, sbb", |a| {
                a.mov(esi, (DATA + 0x40) as i32)?;
                a.mov(edi, (DATA + 0x60) as i32)?;
                a.mov(ecx, 8)?;
                a.cmp(ecx, 1)?;
                a.repe().cmpsb()?;
                a.sbb(eax, eax)?;
                a.ret()
            }),
            |ctx, text| {
                text(ctx, 0x40, b"abcdXfgh");
                text(ctx, 0x60, b"abcdYfgh");
            },
            [DATA + 0x45, DATA + 0x65, 3, 0x85],
            Some(0xffff_ffff),
        ),
        (
            // The other way round, 0x59 - 0x58: no borrow, sbb gives 0 (zero, even parity),
            // though the flags before the instruction had one (8 - 9).
            case("memcmp above, sbb", |a| {
                a.mov(esi, (DATA + 0x40) as i32)?;
                a.mov(edi, (DATA + 0x60) as i32)?;
                a.mov(ecx, 8)?;
                a.cmp(ecx, 9)?;
                a.repe().cmpsb()?;
                a.sbb(eax, eax)?;
                a.ret()
            }),
            |ctx, text| {
                text(ctx, 0x40, b"abcdYfgh");
                text(ctx, 0x60, b"abcdXfgh");
            },
            [DATA + 0x45, DATA + 0x65, 3, 0x44],
            Some(0),
        ),
        (
            // DF is still set after a compare down: three equal bytes from the last one, then
            // lodsb reads the 'X' at +0x44 and steps esi down once more. The flags before the
            // instruction are those of 3 - 9 (borrow, negative, not zero).
            case("compare down, then lodsb", |a| {
                a.mov(eax, 0)?;
                a.mov(esi, (DATA + 0x47) as i32)?;
                a.mov(edi, (DATA + 0x67) as i32)?;
                a.mov(ecx, 3)?;
                a.cmp(ecx, 9)?;
                a.std()?;
                a.repe().cmpsb()?;
                a.lodsb()?;
                a.cld()?;
                a.ret()
            }),
            |ctx, text| {
                text(ctx, 0x40, b"abcdXfgh");
                text(ctx, 0x60, b"abcdXfgh");
            },
            [DATA + 0x43, DATA + 0x64, 0, 0x44],
            Some(0x58),
        ),
    ];
    for ((name, body), set, [src, dst, count, flags], acc) in v {
        let prep = |_: usize, ctx: &mut Context| {
            ctx.cpu.regs.esi = DATA;
            set(ctx, &text);
        };
        let oracle = |_: &str, _: usize, c: &crate::tests_tcexec_fns::Out, i: &_| {
            for o in [c, i] {
                let o: &crate::tests_tcexec_fns::Out = o;
                assert_eq!(
                    (o.regs[ESI], o.regs[EDI], o.regs[ECX], o.flags & ARITH),
                    (src, dst, count, flags),
                    "{name}"
                );
                if let Some(acc) = acc {
                    assert_eq!(o.regs[EAX], acc, "{name}: eax");
                }
            }
            Vec::new()
        };
        let hooks = Hooks {
            prep: &prep,
            oracle: &oracle,
        };
        check_hooked(
            "tc_rep_compare_known",
            vec![fun(&name, body, vec![])],
            2,
            &hooks,
        );
    }
}

/// The compare's flags are made where the instruction ends, not each time round: the block
/// that loops on itself has no parity count (PF, the costliest flag) before its back edge.
/// The counted build keeps the edge through the head's test of ecx.
#[test]
fn tc_rep_compare_shape() {
    let (name, body) = compare_case(compare_forms()[0], false, After::Read);
    crate::tests_tcexec_fns::check_ir(
        "tc_rep_compare_shape",
        vec![fun(&name, body, vec![])],
        4,
        &Hooks::none(),
        false,
        |ll| {
            // A block's text is cut into parts at its branches (`b1`, `b1_t1`, `b1_f2`, ..).
            // The parts of the block that loops on itself, each with its text and the labels
            // it branches to.
            let mut loops = 0;
            for f in ll.split("\ndefine ").skip(1) {
                let mut parts: Vec<(&str, &str)> = Vec::new();
                for part in f.split("\nb").skip(1) {
                    let Some((label, text)) = part.split_once(":\n") else {
                        continue;
                    };
                    parts.push((label, text));
                }
                let targets = |text: &str| -> Vec<String> {
                    text.split("label %b")
                        .skip(1)
                        .map(|t| {
                            t.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                                .next()
                                .unwrap()
                                .to_string()
                        })
                        .collect()
                };
                let block = |label: &str| label.split('_').next().unwrap().to_string();
                for &(head, _) in parts.iter().filter(|(l, _)| !l.contains('_')) {
                    // The parts of this block from which its own head is reached again.
                    let own: Vec<&(&str, &str)> =
                        parts.iter().filter(|(l, _)| block(l) == head).collect();
                    let mut back: Vec<&str> = Vec::new();
                    loop {
                        let n = back.len();
                        for (l, text) in &own {
                            if !back.contains(l)
                                && targets(text)
                                    .iter()
                                    .any(|t| t == head || back.contains(&t.as_str()))
                            {
                                back.push(l);
                            }
                        }
                        if back.len() == n {
                            break;
                        }
                    }
                    if back.is_empty() {
                        continue;
                    }
                    loops += 1;
                    assert!(back.contains(&head), "the head is on the loop:\n{f}");
                    for (l, text) in &own {
                        assert!(
                            !back.contains(l) || !text.contains("ctpop"),
                            "flags built on the way round the loop, in b{l}:\n{f}"
                        );
                    }
                    // The exit builds them.
                    assert!(
                        own.iter().any(|(_, text)| text.contains("ctpop")),
                        "no flags at the exit:\n{f}"
                    );
                }
            }
            assert!(loops > 0, "no block loops on itself:\n{ll}");
        },
    );
}
