//! tc's `rep movs` and `rep stos` (ir::Op::RepStr, runtime `tcir_rep_movs`/`tcir_rep_stos`).
//! The interpreter shares the general runtime path, so what they must do is held
//! to a model of the Intel SDM's here (vol. 2B MOVS, STOS, REP), and what they do beyond
//! registers and memory (noting copied code, runtime code_copy.rs) to calls through the copy.

use std::collections::BTreeMap;
use std::ffi::{c_int, c_void};
use std::sync::Mutex;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};

use iced_x86::IcedError;
use iced_x86::code_asm::*;
use runtime::{Context, Flags, FuncFn};

use crate::tests_exec::{Asm, case};
use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{DATA, DATA_LEN, Hooks, STACK, check_hooked, fun};
use crate::{front, ir};

/// `Out::regs`' order.
const EAX: usize = 0;
const ECX: usize = 1;
const EDX: usize = 2;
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
/// The routines' size in dwords.
const DWORDS: u32 = 6;
/// Where their immediate byte is: past the 16 bytes a changed copy is known by (code_copy.rs).
const IMM: i32 = 17;
/// mov ecx, 0x01010101; mov ecx, 0x02020202; mov ecx, 0x03030303; nop; mov eax, imm32; ret,
/// padded to six dwords.
const fn returns(v: u8) -> [u8; 24] {
    [
        0xb9, 1, 1, 1, 1, 0xb9, 2, 2, 2, 2, 0xb9, 3, 3, 3, 3, 0x90, 0xb8, v, 0x11, 0, 0, 0xc3,
        0xcc, 0xcc,
    ]
}

/// Calls of `routine`.
static TRANSLATED: AtomicU32 = AtomicU32::new(0);

/// The translation of the bytes at SRC.
fn routine(ctx: &mut Context, entry: u32) -> u32 {
    assert_eq!(entry, SRC, "entered at");
    TRANSLATED.fetch_add(1, Ordering::Relaxed);
    ctx.cpu.regs.ecx = 0x0303_0303;
    ctx.cpu.regs.eax = 0x1111;
    ctx.pop32()
}

static FUNCS: [(u32, FuncFn); 1] = [(SRC, routine)];

/// A function copied with `rep movs` and called at the copy: its translation runs, once per
/// call. Patched after the copy (issue 58), or with other code copied over it (issue 905), the
/// bytes there run instead. Nothing is noted when the copy is made: dispatch finds the function
/// by the bytes at the copy and compares them at every call (runtime code_copy.rs). A process
/// of its own: what dispatch knows of an address is the program's.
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
        a.mov(ecx, DWORDS)?;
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
                a.mov(ecx, 4 * DWORDS)?;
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
                a.mov(byte_ptr(ebp + IMM), 0x22)?;
                a.call(ebp)?;
                a.ret()
            }),
            0x1122,
            None,
            0,
        ),
        (
            case("copy overwritten from a data page", move |a| {
                copy(a, SRC)?;
                a.call(ebp)?;
                a.mov(edx, eax)?;
                copy(a, DATA)?;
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
                    a.mov(esi, DATA + IMM as u32)?;
                    a.lea(edi, dword_ptr(ebp + IMM))?;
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
            case(
                "the immediate's dword overwritten from a data page",
                move |a| {
                    copy(a, SRC)?;
                    a.call(ebp)?;
                    a.mov(edx, eax)?;
                    a.mov(esi, DATA + 16)?;
                    a.lea(edi, dword_ptr(ebp + 16))?;
                    a.mov(ecx, 1)?;
                    a.rep().movsd()?;
                    a.call(ebp)?;
                    a.ret()
                },
            ),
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
