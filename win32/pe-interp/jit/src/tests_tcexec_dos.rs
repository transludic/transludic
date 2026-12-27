//! tc IR in a flat DOS module (deusex-web task 2707; front::tcfn::form_dos): int, the ports,
//! the interrupt flag, segment bases, far pointers, 16-bit addressing, far returns and calls,
//! the flags across calls, the frame-copy watch and the interrupt check at loop heads. The DOS
//! layer is a recorder here (`Call`): each test states what it must have been asked, in which
//! machine state, and what the program does with the answers. The expected values are the
//! documented ones: Intel SDM vol. 2 for the instructions, DPMI 0.9 for interrupts and
//! exceptions, and the runtime hooks' contract (runtime dos.rs). Where the interpreter runs the
//! instruction, it is compared too.
//!
//! The hooks, the selectors' bases and the interrupt flag are the process's, and other tests
//! run with none installed: each test here runs in a process of its own (`alone`).

use std::collections::BTreeMap;
use std::sync::Mutex;

use iced_x86::code_asm::*;
use runtime::{Context, Flags, dos, interrupt};

use crate::tests_exec::{Asm, case, jcc};
use crate::tests_tcexec_fns::{DATA, DATA_LEN, DONE, Dos, Hooks, Out, STACK, STACK_LO};
use crate::tests_tcexec_fns::{check_both, fun};

const RUNS: usize = 64;
/// Flat (base 0) and based selectors.
const FLAT: u16 = 0x23;
const SEL_ES: u16 = 0x100;
const SEL_FS: u16 = 0x108;
const SEL_GS: u16 = 0x110;
const SEL_DS: u16 = 0x118;
const SEL_SS: u16 = 0x120;
const SEL_CODE_RO: u16 = 0x128;
const SEL_DATA_RO: u16 = 0x130;
const SEL_RING0: u16 = 0x138;
const SEL_CALLGATE: u16 = 0x140;
const SEL_TSS32: u16 = 0x148;
const SEL_CONF_CODE: u16 = 0x150;
const BASES: [(u16, u32); 6] = [
    (FLAT, 0),
    (SEL_ES, 0x40),
    (SEL_FS, 0x80),
    (SEL_GS, 0xC0),
    (SEL_DS, 0x20),
    (SEL_SS, 0x60),
];

/// What the DOS layer was asked, and the machine state it saw.
#[derive(Clone, Debug, PartialEq)]
struct Call {
    /// "int", "in", "out" or "irq".
    what: &'static str,
    /// The vector or port.
    n: u32,
    /// int: the next instruction's address; in, out: the size in bits.
    arg: u32,
    /// out: the value.
    v: u32,
    /// eax, ecx, edx, ebx, esi, edi, esp, ebp.
    regs: [u32; 8],
    es: u16,
    cf: bool,
    enabled: bool,
}

static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());

fn calls() -> std::sync::MutexGuard<'static, Vec<Call>> {
    CALLS.lock().unwrap_or_else(|e| e.into_inner())
}

fn note(ctx: &Context, what: &'static str, n: u32, arg: u32, v: u32) -> u32 {
    let g = &ctx.cpu.regs;
    let mut c = calls();
    c.push(Call {
        what,
        n,
        arg,
        v,
        regs: [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp],
        es: g.es,
        cf: ctx.cpu.flags.contains(Flags::CF),
        enabled: dos::interrupts_enabled(),
    });
    c.iter().filter(|c| c.what == what).count() as u32
}

/// The services: 21h changes eax, CF (ebx's low bit), es, memory, st0 and xmm1; 60h requests a
/// runtime interrupt; 61h returns the frames counted; others only record.
fn on_int(ctx: &mut Context, n: u8, next: u32) {
    note(ctx, "int", n as u32, next, 0);
    match n {
        0x21 => {
            ctx.cpu.regs.eax = ctx.cpu.regs.eax.rotate_left(8) ^ 0x5a;
            let cf = ctx.cpu.regs.ebx & 1 != 0;
            ctx.cpu.flags.set(Flags::CF, cf);
            ctx.cpu.regs.es = SEL_ES;
            let v = ctx.memory.read::<u32>(DATA);
            ctx.memory.write::<u32>(DATA, !v);
            let top = ctx.cpu.fpu.st_top & 7;
            ctx.cpu.fpu.st[top] = 1234.5;
            ctx.cpu64.xmm[1] = 0x1111_2222_3333_4444_5555_6666_7777_8888;
        }
        0x60 => interrupt::request(),
        0x61 => ctx.cpu.regs.eax = dos::take_frames(),
        _ => {}
    }
}

/// The k'th input (from 1): every byte differs, so a wrong size or merge shows.
fn input(k: u32) -> u32 {
    0x81c3_a5e7u32.wrapping_mul(2 * k + 1)
}

fn on_in(ctx: &mut Context, port: u16, size: usize) -> u32 {
    let v = input(note(ctx, "in", port as u32, size as u32, 0));
    // A tick comes due with the third input (tc_dos_loop_head).
    if port == 0x3da && calls().iter().filter(|c| c.what == "in").count() == 3 {
        interrupt::request();
    }
    match size {
        8 => v & 0xff,
        16 => v & 0xffff,
        _ => v,
    }
}

fn on_out(ctx: &mut Context, port: u16, size: usize, v: u32) {
    note(ctx, "out", port as u32, size as u32, v);
}

/// The selectors' descriptors: es's a 4 GB data segment, fs's a 16-bit one of 64 KB, plus
/// extra descriptors for verr/verw/lar/lsl privilege and system-type tests; no others.
fn descriptor(sel: u16) -> Option<dos::Descriptor> {
    let (limit, rights) = match sel {
        SEL_ES => (0xffff_ffff, 0x00c0_f200),
        SEL_FS => (0x0000_ffff, 0x0000_f300),
        SEL_CODE_RO => (0xffff_ffff, 0x00c0_fa00),
        SEL_DATA_RO => (0xffff_ffff, 0x00c0_f000),
        SEL_RING0 => (0xffff_ffff, 0x00c0_9200),
        SEL_CALLGATE => (0x0000_0000, 0x0000_ec00),
        SEL_TSS32 => (0x0000_0067, 0x0000_e900),
        SEL_CONF_CODE => (0xffff_ffff, 0x00c0_9e00),
        _ => return None,
    };
    Some(dos::Descriptor { limit, rights })
}

/// The tick's handler: counts at DATA + 0x10 and, for ebp = 1, changes edx and CF.
fn on_irq(ctx: &mut Context) {
    note(ctx, "irq", 0, 0, 0);
    let v = ctx.memory.read::<u32>(DATA + 0x10);
    ctx.memory.write::<u32>(DATA + 0x10, v.wrapping_add(1));
    if ctx.cpu.regs.ebp == 1 {
        ctx.cpu.regs.edx ^= 0xff00;
        ctx.cpu.flags.toggle(Flags::CF);
    }
}

/// Runs test `name` in a process of its own: true there, once the DOS layer is installed.
fn alone(name: &str) -> bool {
    const CHILD: &str = "TCDOS_TEST_CHILD";
    if std::env::var_os(CHILD).is_some() {
        dos::set_hooks(dos::Hooks {
            int: on_int,
            port_in: on_in,
            port_out: on_out,
            descriptor,
        });
        interrupt::set_handler(on_irq);
        for (sel, base) in BASES {
            dos::set_seg_base(sel, base);
        }
        assert_eq!(dos::seg_base_of(SEL_ES), 0x40, "the seg-bases feature");
        return true;
    }
    let me = std::env::current_exe().expect("the test program");
    let out = std::process::Command::new(me)
        .args([&format!("tests_tcexec_dos::{name}"), "--exact"])
        .env(CHILD, "1")
        .output()
        .expect("the test program again");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && text.contains("1 passed"),
        "{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    false
}

/// The state a run starts from.
#[derive(Clone)]
struct Pre {
    regs: [u32; 8],
    mem: Vec<u8>,
}

/// The windows' bytes as `Out::mem` has them.
fn index(a: u32) -> usize {
    if (STACK_LO..STACK + 4).contains(&a) {
        (DATA_LEN + a - STACK_LO) as usize
    } else {
        assert!((DATA..DATA + DATA_LEN).contains(&a), "{a:#x}: no window");
        (a - DATA) as usize
    }
}

fn get(mem: &[u8], a: u32, size: u32) -> u32 {
    (0..size).fold(0, |v, k| v | (mem[index(a + k)] as u32) << (8 * k))
}

fn put(mem: &mut [u8], a: u32, size: u32, v: u32) {
    for k in 0..size {
        mem[index(a + k)] = (v >> (8 * k)) as u8;
    }
}

/// One run's end and what the DOS layer was asked in it.
struct End<'a> {
    out: &'a Out,
    calls: &'a [Call],
}

impl End<'_> {
    fn mem(&self, a: u32, size: u32) -> u32 {
        get(&self.out.mem, a, size)
    }
    /// The calls without their machine state: (what, n, arg or 0 for int, v).
    fn asked(&self) -> Vec<(&'static str, u32, u32, u32)> {
        let arg = |c: &Call| if c.what == "int" { 0 } else { c.arg };
        self.calls
            .iter()
            .map(|c| (c.what, c.n, arg(c), c.v))
            .collect()
    }
}

/// `Out::regs`' order.
const EAX: usize = 0;
const ECX: usize = 1;
const EDX: usize = 2;
const EBX: usize = 3;
const ESI: usize = 4;
const EDI: usize = 5;
const ESP: usize = 6;
const EBP: usize = 7;

type Oracle<'a> = &'a dyn Fn(&str, usize, &Pre, &End) -> Vec<String>;

/// Runs `cases` (name, body, callees) in a flat DOS module. `inputs` sets each run's inputs;
/// `oracle` lists what is wrong in a run's end. `interp`: the interpreter has every instruction
/// here and is held to the same oracle, its calls and state equal to the compiled code's.
fn run(
    name: &str,
    interp: bool,
    cases: Vec<(String, Asm, Vec<Asm>)>,
    inputs: impl Fn(usize, &mut Context),
    oracle: Oracle,
) {
    let pre: Mutex<BTreeMap<usize, Pre>> = Mutex::new(BTreeMap::new());
    // The compiled run's calls, taken when the interpreter's run starts.
    let first: Mutex<Vec<Call>> = Mutex::new(Vec::new());
    let prep = |k: usize, ctx: &mut Context| {
        let r = &mut ctx.cpu.regs;
        (r.ds, r.es, r.fs, r.gs, r.ss) = (FLAT, FLAT, FLAT, FLAT, FLAT);
        dos::set_if(true);
        dos::watch_frame_copies(0, u32::MAX);
        dos::take_frames();
        interrupt::set_max_depth(u32::MAX);
        inputs(k, ctx);
        *first.lock().unwrap() = std::mem::take(&mut *calls());
        let g = &ctx.cpu.regs;
        let regs = [g.eax, g.ecx, g.edx, g.ebx, g.esi, g.edi, g.esp, g.ebp];
        let mem = (DATA..DATA + DATA_LEN)
            .chain(STACK_LO..STACK + 4)
            .map(|a| ctx.memory.read::<u8>(a))
            .collect();
        pre.lock().unwrap().insert(k, Pre { regs, mem });
    };
    let check = |name: &str, k: usize, c: &Out, i: &Out| {
        let p = pre.lock().unwrap()[&k].clone();
        let second = std::mem::take(&mut *calls());
        // Without the interpreter there is one start, and the calls since are the compiled's.
        let compiled = if interp {
            std::mem::take(&mut *first.lock().unwrap())
        } else {
            second.clone()
        };
        let tag = |who: &str, v: Vec<String>| -> Vec<String> {
            v.into_iter().map(|s| format!("{who}: {s}")).collect()
        };
        let end = |out, calls| End { out, calls };
        let mut bad = tag("compiled", oracle(name, k, &p, &end(c, &compiled[..])));
        if interp {
            bad.extend(tag("interp", oracle(name, k, &p, &end(i, &second[..]))));
            if compiled != second {
                bad.push(format!("asked {compiled:x?}, interp {second:x?}"));
            }
        }
        bad
    };
    let v: Vec<_> = cases
        .into_iter()
        .map(|(n, body, callees)| {
            let mut f = fun(&n, body, callees);
            f.dos = Some(Dos {
                interp,
                vga_planar: false,
            });
            f
        })
        .collect();
    let hooks = Hooks {
        prep: &prep,
        oracle: &check,
    };
    // Both modules: x86-64's has the host's own rep movs and stos, which DOS mustn't get.
    check_both(name, &v, RUNS, &hooks);
}

fn one((name, body): (String, Asm)) -> Vec<(String, Asm, Vec<Asm>)> {
    vec![(name, body, Vec::new())]
}

fn want<T: PartialEq + std::fmt::Debug>(bad: &mut Vec<String>, what: &str, got: T, want: T) {
    if got != want {
        bad.push(format!("{what} {got:x?}, want {want:x?}"));
    }
}

fn none(_: usize, _: &mut Context) {}

// ---- int

/// `int 21h`: the service sees every register, flag and memory write before it, and the code
/// after it sees all it changed: eax, CF, es (its base in the next es: access), memory already
/// read once, st0 and an xmm register. The address given is the next instruction's.
#[test]
fn tc_dos_int() {
    if !alone("tc_dos_int") {
        return;
    }
    run(
        "tc_dos_int",
        true,
        one(case("int 21h", |a| {
            a.mov(ecx, dword_ptr(esi))?; // read before the service changes it
            a.mov(dword_ptr(esi + 4), 0x600d_f00d)?;
            a.fld1()?;
            a.lea(edx, dword_ptr(ecx + 3))?;
            a.mov(eax, 0x4c12_3400)?;
            a.stc()?;
            a.int(0x21)?;
            a.setc(bl)?;
            a.mov(edx, dword_ptr(esi))?;
            a.mov(byte_ptr(DATA + 0x30).es(), 0x77)?;
            a.fstp(qword_ptr(esi + 0x20))?;
            a.movdqu(xmmword_ptr(esi + 0x50), xmm1)?;
            a.ret()
        })),
        none,
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let m = get(&p.mem, DATA, 4);
            let [c] = e.calls else {
                return vec![format!("calls {:x?}", e.calls)];
            };
            want(&mut bad, "asked", (c.what, c.n), ("int", 0x21));
            want(&mut bad, "eax in", c.regs[EAX], 0x4c12_3400);
            want(&mut bad, "ecx in", c.regs[ECX], m);
            want(&mut bad, "edx in", c.regs[EDX], m.wrapping_add(3));
            want(&mut bad, "esp in", c.regs[ESP], STACK);
            want(&mut bad, "CF in", c.cf, true);
            want(&mut bad, "write before", e.mem(DATA + 4, 4), 0x600d_f00d);
            want(&mut bad, "eax", e.out.regs[EAX], 0x1234_004cu32 ^ 0x5a);
            let set = p.regs[EBX] & !0xff | p.regs[EBX] & 1;
            want(&mut bad, "setc", e.out.regs[EBX], set);
            want(&mut bad, "[esi] again", e.out.regs[EDX], !m);
            want(&mut bad, "es:", e.mem(DATA + 0x70, 1), 0x77);
            let st = (e.mem(DATA + 0x24, 4) as u64) << 32 | e.mem(DATA + 0x20, 4) as u64;
            want(&mut bad, "st0", f64::from_bits(st), 1234.5);
            want(&mut bad, "xmm1", e.mem(DATA + 0x50, 4), 0x7777_8888);
            want(&mut bad, "xmm1 high", e.mem(DATA + 0x5c, 4), 0x1111_2222);
            bad
        },
    );
}

/// Every vector reaches the service, in order, and `int` ends no block: the address given is
/// the following instruction's (int n is 2 bytes long).
#[test]
fn tc_dos_int_vectors() {
    if !alone("tc_dos_int_vectors") {
        return;
    }
    const V: [u32; 6] = [0x10, 0x16, 0x33, 0x2f, 0x31, 0xff];
    run(
        "tc_dos_int_vectors",
        true,
        one(case("int n", |a| {
            for v in V {
                a.int(v)?;
            }
            a.ret()
        })),
        none,
        &|_, _, _, e| {
            let mut bad = Vec::new();
            let got: Vec<u32> = e.calls.iter().map(|c| c.n).collect();
            want(&mut bad, "vectors", got, V.to_vec());
            let at = e.calls.first().map_or(0, |c| c.arg);
            let next: Vec<u32> = e.calls.iter().map(|c| c.arg - at).collect();
            want(&mut bad, "next", next, vec![0, 2, 4, 6, 8, 10]);
            want(&mut bad, "function start", at % 0x200, 2);
            bad
        },
    );
}

// ---- Ports (Intel SDM vol. 2A IN, vol. 2B OUT: an immediate port is 8 bits, dx 16; al, ax or
// eax alone changes).

#[test]
fn tc_dos_ports() {
    if !alone("tc_dos_ports") {
        return;
    }
    run(
        "tc_dos_ports",
        true,
        one(case("in and out", |a| {
            a.mov(edx, 0x0003_03c9)?;
            a.in_(al, 0x60)?;
            a.mov(dword_ptr(esi), eax)?;
            a.in_(ax, dx)?;
            a.mov(dword_ptr(esi + 4), eax)?;
            a.in_(eax, dx)?;
            a.mov(dword_ptr(esi + 8), eax)?;
            a.mov(eax, 0x1234_5678)?;
            a.out(0x21, al)?;
            a.out(dx, al)?;
            a.out(dx, ax)?;
            a.out(dx, eax)?;
            a.ret()
        })),
        none,
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let byte = p.regs[EAX] & !0xff | input(1) & 0xff;
            want(&mut bad, "in al", e.mem(DATA, 4), byte);
            let word = byte & 0xffff_0000 | input(2) & 0xffff;
            want(&mut bad, "in ax", e.mem(DATA + 4, 4), word);
            want(&mut bad, "in eax", e.mem(DATA + 8, 4), input(3));
            want(
                &mut bad,
                "asked",
                e.asked(),
                vec![
                    ("in", 0x60, 8, 0),
                    ("in", 0x3c9, 16, 0),
                    ("in", 0x3c9, 32, 0),
                    ("out", 0x21, 8, 0x78),
                    ("out", 0x3c9, 8, 0x78),
                    ("out", 0x3c9, 16, 0x5678),
                    ("out", 0x3c9, 32, 0x1234_5678),
                ],
            );
            bad
        },
    );
}

/// ins and outs, single and rep, both directions (Intel SDM vol. 2A INS, vol. 2B OUTS, REP):
/// outs reads ds:esi (an override applies), ins writes es:edi; rep counts ecx down to 0, none
/// when it starts at 0. Not compared with the interpreter, which has neither (deusex-web issue
/// 2961).
#[test]
fn tc_dos_string_ports() {
    if !alone("tc_dos_string_ports") {
        return;
    }
    let steps = |k: usize| (k % 6) as u32;
    run(
        "tc_dos_string_ports",
        false,
        one(case("ins and outs", |a| {
            a.mov(edx, 0x3c9)?;
            a.outsb()?;
            a.outsw()?;
            a.rep().outsb()?;
            a.mov(ecx, 3)?;
            a.std()?;
            a.lea(esi, dword_ptr(esi + 0x20))?;
            a.rep().outsw()?;
            a.cld()?;
            a.mov(eax, SEL_ES as i32)?;
            a.mov(es, ax)?;
            a.insb()?;
            a.insw()?;
            a.mov(ecx, 5)?;
            a.rep().insb()?;
            a.ret()
        })),
        |k, ctx| ctx.cpu.regs.ecx = steps(k),
        &|_, k, p, e| {
            let mut bad = Vec::new();
            let n = steps(k);
            let src = |a: u32, size| get(&p.mem, a, size);
            let mut asked = vec![
                ("out", 0x3c9, 8, src(DATA, 1)),
                ("out", 0x3c9, 16, src(DATA + 1, 2)),
            ];
            asked.extend((0..n).map(|b| ("out", 0x3c9, 8, src(DATA + 3 + b, 1))));
            let hi = DATA + 3 + n + 0x20;
            asked.extend((0..3).map(|w| ("out", 0x3c9, 16, src(hi - 2 * w, 2))));
            asked.push(("in", 0x3c9, 8, 0));
            asked.push(("in", 0x3c9, 16, 0));
            asked.extend((0..5).map(|_| ("in", 0x3c9, 8, 0)));
            want(&mut bad, "asked", e.asked(), asked);
            want(&mut bad, "esi", e.out.regs[ESI], hi - 6);
            want(&mut bad, "edi", e.out.regs[EDI], p.regs[EDI] + 8);
            want(&mut bad, "ecx", e.out.regs[ECX], 0);
            let to = p.regs[EDI] + 0x40;
            want(&mut bad, "insb", e.mem(to, 1), input(1) & 0xff);
            want(&mut bad, "insw", e.mem(to + 1, 2), input(2) & 0xffff);
            for b in 0..5 {
                want(
                    &mut bad,
                    "rep insb",
                    e.mem(to + 3 + b, 1),
                    input(3 + b) & 0xff,
                );
            }
            bad
        },
    );
}

/// insd and outsd (Intel SDM vol. 2A INS, vol. 2B OUTS): four bytes a step, both directions.
#[test]
fn tc_dos_string_ports_dword() {
    if !alone("tc_dos_string_ports_dword") {
        return;
    }
    run(
        "tc_dos_string_ports_dword",
        false,
        one(case("insd and outsd", |a| {
            a.mov(edx, 0x1f0)?;
            a.outsd()?;
            a.mov(ecx, 2)?;
            a.rep().outsd()?;
            a.insd()?;
            a.lea(edi, dword_ptr(edi + 8))?;
            a.std()?;
            a.mov(ecx, 2)?;
            a.rep().insd()?;
            a.cld()?;
            a.ret()
        })),
        none,
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let src = |n: u32| ("out", 0x1f0, 32, get(&p.mem, DATA + 4 * n, 4));
            let mut asked = vec![src(0), src(1), src(2)];
            asked.extend([("in", 0x1f0, 32, 0); 3]);
            want(&mut bad, "asked", e.asked(), asked);
            want(&mut bad, "esi", e.out.regs[ESI], DATA + 12);
            want(&mut bad, "edi", e.out.regs[EDI], p.regs[EDI] + 4);
            want(&mut bad, "ecx", e.out.regs[ECX], 0);
            for (at, n) in [(0, 1), (12, 2), (8, 3)] {
                want(&mut bad, "insd", e.mem(p.regs[EDI] + at, 4), input(n));
            }
            bad
        },
    );
}

/// lar and lsl (Intel SDM vol. 2A): with a descriptor, ZF set and the destination loaded (its
/// low word with a 66h prefix, the rest of the register kept); a selector without one, or a
/// null one, ZF clear and the destination kept. The selector is the source's low word; the
/// other flags stay. The interpreter has neither.
#[test]
fn tc_dos_descriptors() {
    if !alone("tc_dos_descriptors") {
        return;
    }
    const SELS: [u32; 6] = [
        SEL_ES as u32,
        0xabcd_0000 | SEL_FS as u32,
        SEL_GS as u32,
        0,
        3,
        0xffff_0000 | SEL_ES as u32,
    ];
    let sel = |k: usize| SELS[k % SELS.len()];
    // The flags before each: CF and ZF from k. setcc's bytes go to esi.
    let body = case("lar and lsl", |a| {
        for (n, bytes) in [
            &[0x0f, 0x02, 0xc1][..],   // lar eax, ecx
            &[0x0f, 0x03, 0xd1],       // lsl edx, ecx
            &[0x66, 0x0f, 0x02, 0xd9], // lar bx, cx
            &[0x66, 0x0f, 0x03, 0x2f], // lsl bp, [edi]
        ]
        .into_iter()
        .enumerate()
        {
            let at = 0x40 + 2 * n as i32;
            a.cmp(eax, eax)?; // ZF
            a.bt(dword_ptr(edi + 4), 0)?; // CF; ZF stays
            a.db(bytes)?;
            a.sete(byte_ptr(esi + at))?;
            a.setb(byte_ptr(esi + at + 1))?;
        }
        a.ret()
    });
    run(
        "tc_dos_descriptors",
        false,
        one(body),
        |k, ctx| {
            ctx.cpu.regs.ecx = sel(k);
            let at = ctx.cpu.regs.edi;
            ctx.memory.write::<u32>(at, sel(k));
            ctx.memory.write::<u32>(at + 4, k as u32 / 6 & 1);
        },
        &|_, k, p, e| {
            let mut bad = Vec::new();
            let d = descriptor(sel(k) as u16);
            let kept = |r: usize| p.regs[r];
            let low = |r: usize, v: Option<u32>| {
                v.map_or(kept(r), |v| kept(r) & 0xffff_0000 | v & 0xffff)
            };
            let (limit, rights) = (d.map(|d| d.limit), d.map(|d| d.rights));
            let regs = [
                rights.unwrap_or(kept(EAX)),
                limit.unwrap_or(kept(EDX)),
                low(EBX, rights),
                low(7, limit),
            ];
            let r = &e.out.regs;
            want(
                &mut bad,
                "eax edx ebx ebp",
                [r[EAX], r[EDX], r[EBX], r[7]],
                regs,
            );
            let flags = d.is_some() as u32 | (k as u32 / 6 & 1) << 8;
            for n in 0..4 {
                want(&mut bad, "ZF, CF", e.mem(DATA + 0x40 + 2 * n, 2), flags);
            }
            bad
        },
    );
}

/// smsw to memory (Intel SDM vol. 2B SMSW): 16 bits with either operand size, the word after
/// them kept, no flag changed. A program under a DOS extender runs in protected mode with an
/// FPU (vol. 3A 2.5): PE, MP, ET and NE set, EM and TS clear.
#[test]
fn tc_dos_smsw() {
    if !alone("tc_dos_smsw") {
        return;
    }
    let body = case("smsw", |a| {
        a.cmp(eax, eax)?; // ZF
        a.db(&[0x0f, 0x01, 0x27])?; // smsw [edi]
        a.db(&[0x66, 0x0f, 0x01, 0x67, 0x04])?; // smsw [edi + 4], 66h prefix
        a.sete(byte_ptr(esi + 0x40))?;
        a.ret()
    });
    run(
        "tc_dos_smsw",
        true,
        one(body),
        |k, ctx| {
            let at = ctx.cpu.regs.edi;
            ctx.memory.write::<u32>(at, 0xa5a5_0000 | k as u32);
            ctx.memory.write::<u32>(at + 4, 0x5a5a_ffff);
        },
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let at = p.regs[EDI];
            let pe_mp_et_ne = 1 | 1 << 1 | 1 << 4 | 1 << 5;
            want(&mut bad, "[edi]", e.mem(at, 4), 0xa5a5_0000 | pe_mp_et_ne);
            want(
                &mut bad,
                "[edi+4]",
                e.mem(at + 4, 4),
                0x5a5a_0000 | pe_mp_et_ne,
            );
            want(&mut bad, "ZF", e.mem(DATA + 0x40, 1), 1);
            bad
        },
    );
}

/// pushaw and popaw (Intel SDM vol. 2B PUSHA/PUSHAD, POPA/POPAD): eight words on esp, sp as it
/// was before the first; popaw skips sp's word and keeps the registers' upper halves.
#[test]
fn tc_dos_pushaw_popaw() {
    if !alone("tc_dos_pushaw_popaw") {
        return;
    }
    let body = case("pushaw; popaw", |a| {
        a.db(&[0x66, 0x60])?;
        for k in 0..4 {
            a.pop(dword_ptr(esi + 0x40 + 4 * k))?;
        }
        for k in (0..4).rev() {
            a.push(dword_ptr(esi + 0x80 + 4 * k))?;
        }
        a.db(&[0x66, 0x61])?;
        a.ret()
    });
    // di, si, bp, sp, bx, dx, cx, ax: the words from the lowest address up, as `Pre::regs`.
    const ORDER: [usize; 8] = [EDI, ESI, EBP, ESP, EBX, EDX, ECX, EAX];
    let word = |k: usize, n: usize| 0x8001 + 0x0911 * n as u32 + 0x0101 * k as u32;
    run(
        "tc_dos_pushaw_popaw",
        true,
        one(body),
        |k, ctx| {
            for n in 0..8 {
                let at = DATA + 0x80 + 2 * n as u32;
                ctx.memory.write::<u16>(at, word(k, n) as u16);
            }
        },
        &|_, k, p, e| {
            let mut bad = Vec::new();
            for (n, r) in ORDER.into_iter().enumerate() {
                let old = p.regs[r];
                let pushed = e.mem(DATA + 0x40 + 2 * n as u32, 2);
                want(&mut bad, &format!("pushed {n}"), pushed, old & 0xffff);
                let new = old & 0xffff_0000 | word(k, n) & 0xffff;
                let new = if r == ESP { STACK + 4 } else { new };
                want(&mut bad, &format!("register {r}"), e.out.regs[r], new);
            }
            bad
        },
    );
}

/// System instructions (runtime tcir_dos STOPS): the compiled code stops with a report that
/// names the instruction, its address and its function. The code after one never runs, nor
/// does the interpreter.
#[test]
fn tc_dos_system_instructions_stop() {
    use crate::tests_tcexec_fns::{CODE, blocks_of, init, load, stubs};
    use crate::{front, ir, llvm};
    if !alone("tc_dos_system_instructions_stop") {
        return;
    }
    for (n, (name, bytes)) in [
        ("mov to or from a control", &[0x0f, 0x20, 0xc0][..]), // mov eax, cr0
        ("mov to or from a control", &[0x0f, 0x22, 0xc0]),     // mov cr0, eax
        ("mov to or from a control", &[0x0f, 0x23, 0xf8]),     // mov dr7, eax
        ("sidt", &[0x0f, 0x01, 0x0c, 0x24]),
        ("sgdt", &[0x0f, 0x01, 0x04, 0x24]),
        ("lidt", &[0x0f, 0x01, 0x1c, 0x24]),
        ("lgdt", &[0x0f, 0x01, 0x14, 0x24]),
        ("lmsw", &[0x0f, 0x01, 0xf0]),
        ("invlpg", &[0x0f, 0x01, 0x38]),
        ("sldt", &[0x0f, 0x00, 0xc0]),
        ("str", &[0x0f, 0x00, 0xc8]),
        ("lldt", &[0x0f, 0x00, 0xd0]),
        ("ltr", &[0x0f, 0x00, 0xd8]),
        ("clts", &[0x0f, 0x06]),
        ("invd", &[0x0f, 0x08]),
        ("wbinvd", &[0x0f, 0x09]),
    ]
    .into_iter()
    .enumerate()
    {
        // mov ecx, 7; the instruction; mov ecx, 8; ret
        let code = [&[0xb9, 7, 0, 0, 0][..], bytes, &[0xb9, 8, 0, 0, 0, 0xc3]].concat();
        let blocks = blocks_of(&code, CODE, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let f =
            front::tcfn::form_dos(CODE, &refs, false).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        let ll = llvm::module_tc_target(&[&r], &|_| None, false);
        let tag = format!("dos_stop{n}");
        let Some(m) = load(&ll, &stubs(&Default::default()), &tag, &[CODE]) else {
            return;
        };
        let mut ctx = crate::tests_exec::test_ctx(1);
        init(&mut ctx, 0);
        let e = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime::tcir::enter(&mut ctx, CODE, CODE, m.fns[0])
        }))
        .expect_err(name);
        let text = e.downcast_ref::<String>().cloned().unwrap_or_default();
        let at = CODE + 5;
        assert!(
            text.contains(name) && text.contains(&format!("at {at:#x} in function {CODE:#x}")),
            "{name}: {text}"
        );
        let failure = runtime::take_failure();
        assert_eq!(failure, Some(("dos-system-instruction", at)), "{name}");
        assert_eq!(ctx.cpu.regs.ecx, 7, "{name}: the state at the stop");
    }
}

// ---- The interrupt flag (Intel SDM vol. 2A CLI, vol. 2B STI, PUSHF, POPF: eflags bit 9).

#[test]
fn tc_dos_interrupt_flag() {
    if !alone("tc_dos_interrupt_flag") {
        return;
    }
    run(
        "tc_dos_interrupt_flag",
        true,
        one(case("cli sti pushfd popfd", |a| {
            a.pushfd()?;
            a.cli()?;
            a.pushfd()?;
            a.int(0x80)?; // off
            a.sti()?;
            a.pushfd()?;
            a.int(0x80)?; // on
            for v in [0x0002, 0x0202] {
                a.push(v)?;
                a.popfd()?;
                a.int(0x80)?; // off, on
            }
            for v in [0x0002, 0x0202] {
                let [lo, hi] = (v as u16).to_le_bytes();
                a.db(&[0x66, 0x68, lo, hi])?; // pushw v
                a.popf()?;
                a.pushf()?;
                a.pop(ax)?;
                a.mov(word_ptr(esi + v / 0x100), ax)?;
            }
            // The program's own idiom: save, off, restore.
            a.pushfd()?;
            a.cli()?;
            a.popfd()?;
            a.int(0x80)?; // on
            a.pop(ecx)?;
            a.pop(edx)?;
            a.pop(ebx)?;
            a.ret()
        })),
        |_, ctx| {
            ctx.cpu.flags = Flags::from_bits_retain(Flags::FIXED_1);
        },
        &|_, _, _, e| {
            let mut bad = Vec::new();
            let on: Vec<bool> = e.calls.iter().map(|c| c.enabled).collect();
            want(&mut bad, "IF", on, vec![false, true, false, true, true]);
            want(&mut bad, "pushfd first", e.out.regs[EBX] & 0x200, 0x200);
            want(&mut bad, "pushfd off", e.out.regs[EDX] & 0x200, 0);
            want(&mut bad, "pushfd on", e.out.regs[ECX] & 0x200, 0x200);
            want(&mut bad, "pushf off", e.mem(DATA, 2) & 0x200, 0);
            want(&mut bad, "pushf on", e.mem(DATA + 2, 2) & 0x200, 0x200);
            bad
        },
    );
}

// ---- Segment bases (a selector's descriptor base is added to every offset through it).

/// Loads, stores and read-modify-writes through es, fs and gs, and ds and ss at base 0; lea
/// adds none (Intel SDM vol. 2A LEA).
#[test]
fn tc_dos_segment_bases() {
    if !alone("tc_dos_segment_bases") {
        return;
    }
    run(
        "tc_dos_segment_bases",
        true,
        one(case("es: fs: gs:", |a| {
            for (r, v) in [(es, SEL_ES), (fs, SEL_FS), (gs, SEL_GS)] {
                a.mov(eax, v as i32)?;
                a.mov(r, ax)?;
            }
            a.mov(eax, dword_ptr(esi).es())?;
            a.mov(ecx, dword_ptr(esi + 4).fs())?;
            a.movzx(edx, word_ptr(esi + 8).gs())?;
            a.add(dword_ptr(esi + 0x10).es(), eax)?;
            a.mov(word_ptr(esi + ebx * 1).fs(), 0x1234)?;
            a.lea(edi, dword_ptr(esi + 0x44).es())?;
            // The base follows the selector: es flat again.
            a.push(ds)?;
            a.pop(es)?;
            a.mov(dword_ptr(esi).es(), 0x0bad_cafe)?;
            a.mov(ebp, dword_ptr(esi + 0x1c))?;
            a.ret()
        })),
        |_, ctx| ctx.cpu.regs.ebx = 0x12,
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let was = |a| get(&p.mem, a, 4);
            let v = was(DATA + 0x40);
            want(&mut bad, "es:[esi]", e.out.regs[EAX], v);
            want(&mut bad, "fs:[esi+4]", e.out.regs[ECX], was(DATA + 0x84));
            want(
                &mut bad,
                "gs: word",
                e.out.regs[EDX],
                was(DATA + 0xc8) & 0xffff,
            );
            let sum = was(DATA + 0x50).wrapping_add(v);
            want(&mut bad, "add es:", e.mem(DATA + 0x50, 4), sum);
            want(&mut bad, "fs: word", e.mem(DATA + 0x92, 2), 0x1234);
            want(&mut bad, "lea", e.out.regs[EDI], DATA + 0x44);
            want(&mut bad, "flat es:", e.mem(DATA, 4), 0x0bad_cafe);
            want(&mut bad, "ds", e.out.regs[7], was(DATA + 0x1c));
            bad
        },
    );
}

/// A function that loads another selector into ds: its base in every plain access (Watcom's
/// startup reads the environment so), the stack's not.
#[test]
fn tc_dos_ds_moves() {
    if !alone("tc_dos_ds_moves") {
        return;
    }
    run(
        "tc_dos_ds_moves",
        true,
        one(case("mov ds", |a| {
            a.push(ds)?;
            a.mov(eax, SEL_DS as i32)?;
            a.mov(ds, ax)?;
            a.mov(ecx, dword_ptr(esi))?;
            a.mov(dword_ptr(esi + 0x100), ecx)?;
            a.lodsb()?;
            a.pop(ds)?;
            a.mov(edx, dword_ptr(esi + 3))?;
            a.ret()
        })),
        none,
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let was = |a| get(&p.mem, a, 4);
            want(&mut bad, "ds:[esi]", e.out.regs[ECX], was(DATA + 0x20));
            want(&mut bad, "to ds:", e.mem(DATA + 0x120, 4), was(DATA + 0x20));
            let byte = was(DATA + 0x20) & 0xff;
            want(&mut bad, "lodsb", e.out.regs[EAX] & 0xff, byte);
            want(&mut bad, "flat again", e.out.regs[EDX], was(DATA + 4));
            want(&mut bad, "esp", e.out.regs[ESP], STACK + 4);
            bad
        },
    );
}

/// The string instructions: es:edi with es's base (no override applies to it), ds:esi with an
/// override's (Intel SDM vol. 2 MOVS, STOS, SCAS, CMPS, LODS), single and rep, both ways.
#[test]
fn tc_dos_strings() {
    if !alone("tc_dos_strings") {
        return;
    }
    run(
        "tc_dos_strings",
        true,
        one(case("strings", |a| {
            a.mov(eax, SEL_ES as i32)?;
            a.mov(es, ax)?;
            a.mov(eax, SEL_FS as i32)?;
            a.mov(fs, ax)?;
            a.mov(eax, 0xa1b2_c3d4u32 as i32)?;
            a.mov(edi, (DATA + 0xc0) as i32)?;
            a.stosb()?;
            a.stosd()?;
            a.mov(ecx, 6)?;
            a.rep().stosw()?;
            a.rep().stosd()?; // ecx 0: none
            a.mov(ecx, 4)?;
            a.rep().movsd()?;
            a.movsb()?;
            // Backwards, bytes.
            a.std()?;
            a.mov(ecx, 3)?;
            a.mov(edi, (DATA + 0x100) as i32)?;
            a.rep().movsb()?;
            a.cld()?;
            // scas: al against es:[edi].
            a.mov(byte_ptr(DATA + 0x160), 0x5b)?;
            a.mov(al, 0x5b)?;
            a.mov(edi, (DATA + 0x110) as i32)?;
            a.mov(ecx, 0x40)?;
            a.repne().scasb()?;
            a.ret()
        })),
        |k, ctx| {
            for n in 0..0x60 {
                let v = (k as u32 * 31 + n * 7) as u8;
                let v = if v == 0x5b { 0 } else { v };
                ctx.memory.write::<u8>(DATA + 0x140 + n, v);
            }
        },
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let mut m = p.mem.clone();
            let to = DATA + 0x100; // 0xc0 + es's base
            put(&mut m, to, 1, 0xd4);
            put(&mut m, to + 1, 4, 0xa1b2_c3d4);
            for w in 0..6 {
                put(&mut m, to + 5 + 2 * w, 2, 0xc3d4);
            }
            for b in 0..17 {
                let v = get(&m, DATA + b, 1);
                put(&mut m, to + 17 + b, 1, v);
            }
            for b in 0..3 {
                let v = get(&m, DATA + 17 - b, 1);
                put(&mut m, DATA + 0x140 - b, 1, v);
            }
            put(&mut m, DATA + 0x160, 1, 0x5b);
            let n = DATA_LEN as usize;
            want(&mut bad, "memory", &e.out.mem[..n], &m[..n]);
            want(&mut bad, "esi", e.out.regs[ESI], DATA + 14);
            // 0x150 + 0x10 is the match: 0x11 bytes looked at.
            want(&mut bad, "scasb edi", e.out.regs[EDI], DATA + 0x121);
            want(&mut bad, "scasb ecx", e.out.regs[ECX], 0x40 - 0x11);
            bad
        },
    );
}

/// A rep movs and a rep stos longer than the ones run in line (16 elements), through es with
/// a base: at its base, on both modules (review B1: x86-64's took the host's own instruction,
/// at the offset alone).
#[test]
fn tc_dos_long_strings() {
    if !alone("tc_dos_long_strings") {
        return;
    }
    run(
        "tc_dos_long_strings",
        true,
        one(case("long rep movs and stos", |a| {
            a.mov(eax, SEL_ES as i32)?;
            a.mov(es, ax)?;
            a.mov(esi, DATA as i32)?;
            a.mov(edi, (DATA + 0x80) as i32)?;
            a.mov(ecx, 0x14)?;
            a.rep().movsd()?;
            a.mov(eax, 0x5a5a_1234)?;
            a.mov(ecx, 0x14)?;
            a.rep().stosd()?;
            a.ret()
        })),
        |k, ctx| {
            for n in 0..0x50 {
                ctx.memory
                    .write::<u8>(DATA + n, (k as u32 * 13 + n * 5 + 1) as u8);
            }
        },
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let mut m = p.mem.clone();
            let to = DATA + 0xc0; // 0x80 + es's base
            for b in 0..0x50 {
                let v = get(&m, DATA + b, 1);
                put(&mut m, to + b, 1, v);
            }
            for d in 0..0x14 {
                put(&mut m, to + 0x50 + 4 * d, 4, 0x5a5a_1234);
            }
            let n = DATA_LEN as usize;
            want(&mut bad, "memory", &e.out.mem[..n], &m[..n]);
            want(&mut bad, "esi", e.out.regs[ESI], DATA + 0x50);
            want(&mut bad, "edi", e.out.regs[EDI], DATA + 0x120);
            want(&mut bad, "ecx", e.out.regs[ECX], 0);
            bad
        },
    );
}

/// `rep movs` onto the watched frame address counts a frame and requests an interrupt; a
/// shorter copy, one elsewhere and `stos` don't (runtime dos.rs `watch_frame_copies`).
#[test]
fn tc_dos_frame_copies() {
    if !alone("tc_dos_frame_copies") {
        return;
    }
    run(
        "tc_dos_frame_copies",
        true,
        one(case("rep movs to the screen", |a| {
            // Longer than the copies run in line (16 elements), which no frame is.
            for (to, dwords) in [(0x100, 0x20), (0x100, 0x1f), (0x104, 0x20), (0x100, 0x20)] {
                a.lea(edi, dword_ptr(esi + to))?;
                a.mov(ecx, dwords)?;
                a.push(esi)?;
                a.rep().movsd()?;
                a.pop(esi)?;
                a.int(0x61)?;
                a.push(eax)?;
            }
            a.pop(edx)?;
            a.pop(ecx)?;
            a.pop(ebx)?;
            a.pop(eax)?;
            a.ret()
        })),
        |_, _| dos::watch_frame_copies(DATA + 0x100, 0x80),
        &|_, _, _, e| {
            let mut bad = Vec::new();
            let r = &e.out.regs;
            let got = [r[EAX], r[EBX], r[ECX], r[EDX]];
            want(&mut bad, "frames", got, [1, 0, 0, 1]);
            bad
        },
    );
}

// ---- Far pointers and the stack segment.

/// les, lds, lfs, lgs (Intel SDM vol. 2A LDS/LES/LFS/LGS/LSS: m16:32, m16:16 with a 16-bit
/// register, whose upper half stays): the offset, then the selector after it, whose base the
/// next access has; the pointer's own address through an overridden segment.
#[test]
fn tc_dos_far_pointers() {
    if !alone("tc_dos_far_pointers") {
        return;
    }
    run(
        "tc_dos_far_pointers",
        true,
        one(case("les lfs lgs lds", |a| {
            a.les(edi, fword_ptr(esi + 0x180))?;
            a.mov(byte_ptr(edi).es(), 0x11)?;
            a.lfs(ebx, fword_ptr(esi + 0x188 - 0x40).es())?; // through es
            a.mov(byte_ptr(ebx).fs(), 0x22)?;
            a.mov(eax, 0x7777_0000)?;
            a.lgs(ax, dword_ptr(esi + 0x190))?;
            a.push(ds)?;
            a.lds(edx, fword_ptr(esi + 0x198))?;
            a.mov(ecx, dword_ptr(edx))?;
            a.pop(ds)?;
            a.ret()
        })),
        |_, ctx| {
            let far = [
                (0x180, DATA + 8, SEL_ES),
                (0x188, DATA + 9, SEL_FS),
                (0x198, DATA, SEL_DS),
            ];
            for (at, off, sel) in far {
                ctx.memory.write::<u32>(DATA + at, off);
                ctx.memory.write::<u16>(DATA + at + 4, sel);
            }
            ctx.memory.write::<u16>(DATA + 0x190, 0x4321);
            ctx.memory.write::<u16>(DATA + 0x192, SEL_GS);
        },
        &|_, _, p, e| {
            let mut bad = Vec::new();
            want(
                &mut bad,
                "les",
                (e.out.regs[EDI], e.out.sregs[2]),
                (DATA + 8, SEL_ES),
            );
            want(
                &mut bad,
                "lfs",
                (e.out.regs[EBX], e.out.sregs[3]),
                (DATA + 9, SEL_FS),
            );
            want(
                &mut bad,
                "lgs",
                (e.out.regs[EAX], e.out.sregs[4]),
                (0x7777_4321, SEL_GS),
            );
            want(
                &mut bad,
                "lds",
                (e.out.regs[EDX], e.out.sregs[1]),
                (DATA, FLAT),
            );
            want(&mut bad, "es:[edi]", e.mem(DATA + 0x48, 1), 0x11);
            want(&mut bad, "fs:[ebx]", e.mem(DATA + 0x89, 1), 0x22);
            want(
                &mut bad,
                "ds:[edx]",
                e.out.regs[ECX],
                get(&p.mem, DATA + 0x20, 4),
            );
            bad
        },
    );
}

/// A program's own stack behind a based selector, with `mov ss; mov esp` and with `lss`: the
/// pushes land at the base plus the offset (the runtime keeps esp linear), and the caller's
/// stack comes back. Not compared with the interpreter, which doesn't add the base (deusex-web
/// issue 2962).
#[test]
fn tc_dos_stack_switch() {
    if !alone("tc_dos_stack_switch") {
        return;
    }
    run(
        "tc_dos_stack_switch",
        false,
        one(case("mov ss; mov esp; lss", |a| {
            a.mov(ebp, esp)?;
            a.mov(ecx, SEL_SS as i32)?;
            a.lea(ebx, dword_ptr(esi + 0x20))?;
            a.mov(ss, cx)?;
            a.mov(esp, ebx)?;
            a.push(0x0abc_def1)?;
            a.lss(esp, fword_ptr(esi + 0x180))?;
            a.push(0x0abc_def2)?;
            a.mov(ecx, FLAT as i32)?;
            a.mov(ss, cx)?;
            a.mov(esp, ebp)?;
            a.ret()
        })),
        |_, ctx| {
            ctx.memory.write::<u32>(DATA + 0x180, DATA + 0x40);
            ctx.memory.write::<u16>(DATA + 0x184, SEL_SS);
        },
        &|_, _, _, e| {
            let mut bad = Vec::new();
            want(&mut bad, "mov esp", e.mem(DATA + 0x7c, 4), 0x0abc_def1);
            want(&mut bad, "lss", e.mem(DATA + 0x9c, 4), 0x0abc_def2);
            want(&mut bad, "ss", e.out.sregs[5], FLAT);
            want(&mut bad, "esp", e.out.regs[ESP], STACK + 4);
            bad
        },
    );
}

/// 16-bit addressing in 32-bit code (Intel SDM vol. 2, table 2-1; vol. 1, 3.7.5): base + index
/// + displacement modulo 64 KB, then the segment's base. `sum` is bx + si.
fn addr16(name: &str, interp: bool, (base, index): (u32, u32), sum: u32) {
    run(
        name,
        interp,
        one(case("es:[bx+si+d]", move |a| {
            a.mov(eax, SEL_ES as i32)?;
            a.mov(es, ax)?;
            a.mov(ebx, base as i32)?;
            a.mov(esi, index as i32)?;
            a.mov(ecx, dword_ptr(bx + si + 4).es())?;
            a.mov(byte_ptr(bx + si).es(), 0x3c)?;
            a.ret()
        })),
        |_, _| dos::set_seg_base(SEL_ES, DATA),
        &move |_, _, p, e| {
            let mut bad = Vec::new();
            want(
                &mut bad,
                "load",
                e.out.regs[ECX],
                get(&p.mem, DATA + sum + 4, 4),
            );
            want(&mut bad, "store", e.mem(DATA + sum, 1), 0x3c);
            bad
        },
    );
}

/// The registers' low halves alone count.
#[test]
fn tc_dos_addr16() {
    if alone("tc_dos_addr16") {
        addr16("tc_dos_addr16", true, (0xdead_0110, 0xbeef_0020), 0x130);
    }
}

/// The sum wraps at 64 KB. Not compared with the interpreter, whose protected-mode addresses
/// don't (runtime interp_isa.rs `ea`: only lea's offset and real mode wrap; deusex-web issue
/// 2959).
#[test]
fn tc_dos_addr16_wraps() {
    if alone("tc_dos_addr16_wraps") {
        let at = (0xdead_8010, 0xbeef_8000);
        addr16("tc_dos_addr16_wraps", false, at, 0x10);
    }
}

// ---- Far control transfers and the flags across calls.

/// `iretd` pops eip, cs and eflags (12 bytes; the runtime restores the flags for the handlers
/// it calls), `retf` eip and cs whatever the selector (every code selector is flat), `retf n`
/// n more.
#[test]
fn tc_dos_far_returns() {
    if !alone("tc_dos_far_returns") {
        return;
    }
    let body = |last: fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError>| {
        move |a: &mut CodeAssembler| {
            a.mov(eax, 0x1357)?;
            a.stc()?;
            last(a)
        }
    };
    let mut cases = one(case("iretd", body(|a| a.iretd())));
    cases.extend(one(case("retf", body(|a| a.retf()))));
    cases.extend(one(case("retf 8", body(|a| a.retf_1(8)))));
    run(
        "tc_dos_far_returns",
        true,
        cases,
        |k, ctx| {
            let at = STACK - 0x40;
            ctx.cpu.regs.esp = at;
            for (n, v) in [DONE, SEL_GS as u32 + k as u32, 0x202]
                .into_iter()
                .enumerate()
            {
                ctx.memory.write::<u32>(at + 4 * n as u32, v);
            }
        },
        &|name, _, _, e| {
            let mut bad = Vec::new();
            let pops = match name {
                "iretd" => 12,
                "retf" => 8,
                _ => 16,
            };
            want(&mut bad, "to", e.out.ret, DONE);
            want(&mut bad, "esp", e.out.regs[ESP], STACK - 0x40 + pops);
            want(&mut bad, "eax", e.out.regs[EAX], 0x1357);
            // iretd restores EFLAGS from the stack image (0x202 -> CF=0); retf preserves CF=1.
            want(
                &mut bad,
                "CF",
                e.out.flags & 1,
                if name == "iretd" { 0 } else { 1 },
            );
            bad
        },
    );
}

/// `call fword ptr [m]` (Intel SDM vol. 2A CALL, far): cs then eip pushed, 4 bytes each, which
/// the callee's retf pops; a timer handler chains to the old one with pushfd before it, and
/// the old one's iretd pops all three. Not compared with the interpreter, which pushes eip alone
/// (deusex-web issue 2960).
#[test]
fn tc_dos_far_call() {
    if !alone("tc_dos_far_call") {
        return;
    }
    let callee = |far: fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError>| -> Asm {
        Box::new(move |a: &mut CodeAssembler| {
            a.mov(ecx, dword_ptr(esp + 4))?;
            a.mov(edx, 0x2468)?;
            far(a)
        })
    };
    let caller = |chain: bool| {
        move |a: &mut CodeAssembler| {
            let ptr = if chain { 0x188 } else { 0x180 };
            if chain {
                a.pushfd()?;
            }
            a.call(fword_ptr(esi + ptr))?;
            a.mov(ebx, esp)?;
            a.ret()
        }
    };
    let mut cases = Vec::new();
    for (chain, name) in [(false, "retf"), (true, "iretd")] {
        let (n, body) = case(name, caller(chain));
        let c = callee(if chain { |a| a.iretd() } else { |a| a.retf() });
        cases.push((n, body, vec![c]));
    }
    // Each callee is the span after its case's own (check_form's layout). Write both far
    // pointers every run so check_both's second pass doesn't depend on a stateful counter.
    run(
        "tc_dos_far_call",
        false,
        cases,
        |_, ctx| {
            for (k, off) in [(0u32, 0x180u32), (1, 0x188)] {
                let to =
                    crate::tests_tcexec_fns::CODE + crate::tests_tcexec_fns::SPAN * (2 * k + 1);
                ctx.memory.write::<u32>(DATA + off, to);
                ctx.memory.write::<u16>(DATA + off + 4, 0x1b);
            }
        },
        &|_, _, _, e| {
            let mut bad = Vec::new();
            want(&mut bad, "cs pushed", e.out.regs[ECX], 0x1b);
            want(&mut bad, "callee ran", e.out.regs[EDX], 0x2468);
            want(&mut bad, "esp after", e.out.regs[EBX], STACK);
            want(&mut bad, "esp", e.out.regs[ESP], STACK + 4);
            bad
        },
    );
}

/// Assembly routines pass status in the flags: a callee's CF reaches its caller (after a
/// `call`, and out of the function), and a function reads its caller's.
#[test]
fn tc_dos_flags_across_calls() {
    if !alone("tc_dos_flags_across_calls") {
        return;
    }
    let callee: Asm = Box::new(|a: &mut CodeAssembler| {
        a.sbb(edx, edx)?; // the caller's CF
        a.bt(eax, 0)?; // the answer
        a.ret()
    });
    let (n, body) = case("CF in, out and through", |a| {
        let mut odd = a.create_label();
        a.sbb(ebx, ebx)?; // CF at the entry
        a.cmp(eax, ecx)?;
        a.call(crate::tests_tcexec_fns::CODE as u64 + 0x200)?;
        a.jc(odd)?;
        a.mov(ecx, 0x100)?;
        a.clc()?;
        a.ret()?;
        a.set_label(&mut odd)?;
        a.mov(ecx, 0x101)?;
        a.stc()?;
        a.ret()
    });
    run(
        "tc_dos_flags_across_calls",
        true,
        vec![(n, body, vec![callee])],
        |k, ctx| ctx.cpu.flags.set(Flags::CF, k % 3 == 0),
        &|_, k, p, e| {
            let mut bad = Vec::new();
            let mask = |b: bool| if b { !0u32 } else { 0 };
            let (a, c) = (p.regs[EAX], p.regs[ECX]);
            want(&mut bad, "CF at entry", e.out.regs[EBX], mask(k % 3 == 0));
            want(&mut bad, "CF to the callee", e.out.regs[EDX], mask(a < c));
            want(&mut bad, "CF back", e.out.regs[ECX], 0x100 | a & 1);
            want(&mut bad, "CF out", e.out.flags & 1, a & 1);
            bad
        },
    );
}

/// Direction flag across flat-DOS calls and returns (issue #3137): hardware x86 does not clear
/// `DF` on `call` or `ret`, and DOS assembly helpers rely on `std` before `call` (or `std` in a
/// callee before `ret`) surviving across the boundary.
#[test]
fn tc_dos_df_across_calls() {
    if !alone("tc_dos_df_across_calls") {
        return;
    }
    let callee_copy: Asm = Box::new(|a: &mut CodeAssembler| {
        a.rep().movsb()?;
        a.ret()
    });
    let (n1, caller_sets_df) = case("std/cld -> call -> rep movsb -> ret -> lodsb", |a| {
        let mut up = a.create_label();
        let mut go = a.create_label();
        a.test(eax, 1)?;
        a.jz(up)?;
        a.std()?;
        a.jmp(go)?;
        a.set_label(&mut up)?;
        a.cld()?;
        a.set_label(&mut go)?;
        a.call(crate::tests_tcexec_fns::CODE as u64 + crate::tests_tcexec_fns::SPAN as u64)?;
        a.lodsb()?;
        a.ret()
    });
    let callee_sets_df: Asm = Box::new(|a: &mut CodeAssembler| {
        let mut up = a.create_label();
        a.test(eax, 1)?;
        a.jz(up)?;
        a.std()?;
        a.ret()?;
        a.set_label(&mut up)?;
        a.cld()?;
        a.ret()
    });
    let (n2, caller_uses_callee_df) = case("call sets DF -> rep movsb -> ret", |a| {
        a.call(crate::tests_tcexec_fns::CODE as u64 + 3 * crate::tests_tcexec_fns::SPAN as u64)?;
        a.rep().movsb()?;
        a.ret()
    });
    run(
        "tc_dos_df_across_calls",
        true,
        vec![
            (n1, caller_sets_df, vec![callee_copy]),
            (n2, caller_uses_callee_df, vec![callee_sets_df]),
        ],
        |k, ctx| {
            ctx.cpu.regs.eax = k as u32;
            ctx.cpu.regs.ecx = 4;
            ctx.cpu.regs.esi = DATA + 0x20;
            ctx.cpu.regs.edi = DATA + 0x60;
            for i in 0..0x40u32 {
                ctx.memory
                    .write::<u8>(DATA + i, (0x10u32 + i + (k as u32 & 7)) as u8);
                ctx.memory.write::<u8>(DATA + 0x40 + i, 0);
            }
        },
        &|name, k, p, e| {
            let mut bad = Vec::new();
            let down = k & 1 != 0;
            let step: i32 = if down { -1 } else { 1 };
            for i in 0..4i32 {
                let src = (DATA + 0x20).wrapping_add_signed(i * step);
                let dst = (DATA + 0x60).wrapping_add_signed(i * step);
                want(
                    &mut bad,
                    &format!("copied byte {i}"),
                    e.mem(dst, 1),
                    get(&p.mem, src, 1),
                );
            }
            want(&mut bad, "ecx", e.out.regs[ECX], 0);
            want(
                &mut bad,
                "edi",
                e.out.regs[EDI],
                (DATA + 0x60).wrapping_add_signed(4 * step),
            );
            want(
                &mut bad,
                "DF out",
                (e.out.flags & Flags::DF.bits()) != 0,
                down,
            );
            if name.starts_with("std/cld") {
                let fifth = (DATA + 0x20).wrapping_add_signed(4 * step);
                want(
                    &mut bad,
                    "lodsb al",
                    e.out.regs[EAX] & 0xff,
                    get(&p.mem, fifth, 1),
                );
                want(
                    &mut bad,
                    "esi",
                    e.out.regs[ESI],
                    (DATA + 0x20).wrapping_add_signed(5 * step),
                );
            } else {
                want(
                    &mut bad,
                    "esi",
                    e.out.regs[ESI],
                    (DATA + 0x20).wrapping_add_signed(4 * step),
                );
            }
            bad
        },
    );
}

/// Two compiled flat-DOS IR functions calling each other through `runtime::tcir::enter_dos` and
/// `runtime::tcir::shim`, both directly and across a depth-bound trampoline bounce (issue #3137).
#[test]
fn tc_dos_df_enter_dos_and_trampoline() {
    use crate::tests_tcexec_fns::{
        CODE, SPAN, assemble, blocks_of, diff, init, interp_until, load, out, stubs,
    };
    use crate::{front, ir, llvm};
    use runtime::tcir::TFn;
    use std::sync::atomic::{AtomicUsize, Ordering};

    if !alone("tc_dos_df_enter_dos_and_trampoline") {
        return;
    }
    const CALLER: u32 = CODE;
    const CALLEE: u32 = CODE + SPAN;
    static T_CALLER: AtomicUsize = AtomicUsize::new(0);
    static T_CALLEE: AtomicUsize = AtomicUsize::new(0);
    static BOUNCES: AtomicUsize = AtomicUsize::new(0);

    fn f_caller(ctx: &mut Context, entry: u32) -> u32 {
        if ctx.depth >= runtime::max_depth() {
            BOUNCES.fetch_add(1, Ordering::Relaxed);
            return entry;
        }
        ctx.depth += 1;
        let t: TFn = unsafe { std::mem::transmute(T_CALLER.load(Ordering::Relaxed)) };
        let r = runtime::tcir::enter_dos(ctx, entry, CALLER, t);
        ctx.depth -= 1;
        r
    }
    fn f_callee(ctx: &mut Context, entry: u32) -> u32 {
        if ctx.depth >= runtime::max_depth() {
            BOUNCES.fetch_add(1, Ordering::Relaxed);
            return entry;
        }
        ctx.depth += 1;
        let t: TFn = unsafe { std::mem::transmute(T_CALLEE.load(Ordering::Relaxed)) };
        let r = runtime::tcir::enter_dos(ctx, entry, CALLEE, t);
        ctx.depth -= 1;
        r
    }
    unsafe extern "C-unwind" fn dispatch_cb(st: *mut u8, entry: u32) -> u32 {
        match entry {
            CALLEE => unsafe { runtime::tcir::shim(st, entry, f_callee) },
            _ => unsafe { runtime::tcir::shim(st, entry, f_caller) },
        }
    }

    let caller_asm: Asm = Box::new(|a: &mut CodeAssembler| {
        let mut up = a.create_label();
        let mut go = a.create_label();
        a.test(eax, 1)?;
        a.jz(up)?;
        a.std()?;
        a.jmp(go)?;
        a.set_label(&mut up)?;
        a.cld()?;
        a.set_label(&mut go)?;
        a.call(CALLEE as u64)?;
        a.lodsb()?;
        a.ret()
    });
    let callee_asm: Asm = Box::new(|a: &mut CodeAssembler| {
        a.rep().movsb()?;
        a.ret()
    });

    let caller_bytes = assemble(&caller_asm, CALLER, "caller");
    let callee_bytes = assemble(&callee_asm, CALLEE, "callee");
    let lower_fn = |pc: u32, bytes: &[u8]| {
        let blocks = blocks_of(bytes, pc, &[]);
        let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
        let f = front::tcfn::form_dos(pc, &refs, false).unwrap();
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        r
    };
    let r_caller = lower_fn(CALLER, &caller_bytes);
    let r_callee = lower_fn(CALLEE, &callee_bytes);
    let callees = [CALLEE].into_iter().collect();
    let resolve = |pc: u32| (pc == CALLEE).then(|| format!("tcc_{pc:x}"));
    let mut ll = llvm::module_tc_target(&[&r_caller, &r_callee], &resolve, false);
    for (var, at) in [
        (
            "@tcir_max_depth",
            &raw const runtime::interrupt::MAX_DEPTH as usize,
        ),
        (
            "@tcir_seg_bases",
            &raw const runtime::dos::SEG_BASES as usize,
        ),
    ] {
        ll = ll.replace(
            &format!("ptr {var}"),
            &format!("ptr inttoptr (i64 {at} to ptr)"),
        );
    }
    let Some(m) = load(&ll, &stubs(&callees), "dos_df_enter_dos", &[CALLER, CALLEE]) else {
        return;
    };
    T_CALLER.store(m.fns[0] as usize, Ordering::Relaxed);
    T_CALLEE.store(m.fns[1] as usize, Ordering::Relaxed);
    unsafe {
        *(m.dlsym_ptr("tcx_cb") as *mut usize) = dispatch_cb as *const () as usize;
    }

    for (max_depth, want_bounce) in [(64u32, false), (1u32, true)] {
        for down in [true, false] {
            let setup = |ctx: &mut Context| {
                init(ctx, down as usize);
                ctx.memory.bytes[CALLER as usize..][..caller_bytes.len()]
                    .copy_from_slice(&caller_bytes);
                ctx.memory.bytes[CALLEE as usize..][..callee_bytes.len()]
                    .copy_from_slice(&callee_bytes);
                let r = &mut ctx.cpu.regs;
                (r.ds, r.es, r.fs, r.gs, r.ss) = (FLAT, FLAT, FLAT, FLAT, FLAT);
                r.eax = down as u32;
                r.ecx = 4;
                r.esi = DATA + 0x20;
                r.edi = DATA + 0x60;
                for i in 0..0x40u32 {
                    ctx.memory.write::<u8>(DATA + i, (0x30 + i) as u8);
                    ctx.memory.write::<u8>(DATA + 0x40 + i, 0);
                }
            };

            let mut cctx = crate::tests_exec::test_ctx(1);
            setup(&mut cctx);
            BOUNCES.store(0, Ordering::Relaxed);
            interrupt::set_max_depth(max_depth);
            let mut pc = CALLER;
            while pc != DONE {
                pc = match pc {
                    p if p >= CALLER && p < CALLER + SPAN => f_caller(&mut cctx, p),
                    p if p >= CALLEE && p < CALLEE + SPAN => f_callee(&mut cctx, p),
                    other => panic!("unexpected pc {other:#x}"),
                };
            }
            interrupt::set_max_depth(u32::MAX);
            if want_bounce {
                assert!(
                    BOUNCES.load(Ordering::Relaxed) >= 1,
                    "expected depth bounce for max_depth={max_depth}, down={down}"
                );
            }
            let got = out(&cctx, pc);

            let mut ictx = crate::tests_exec::test_ctx(1);
            setup(&mut ictx);
            interp_until(&mut ictx, CALLER, 10_000, Some(DONE)).unwrap();
            let want = out(&ictx, DONE);

            let d = diff(&got, &want, 0xfff);
            assert!(
                d.is_empty(),
                "max_depth={max_depth}, down={down}: {d:?}\ncompiled flags={:#x} interp flags={:#x}",
                got.flags,
                want.flags
            );
            assert_eq!(
                (got.flags & Flags::DF.bits()) != 0,
                down,
                "max_depth={max_depth}, down={down}: DF not preserved"
            );
        }
    }
}

// ---- Conditional jumps.

/// The condition codes in opcode order (70h + cc), as `tests_exec::jcc` numbers them.
const CC: [&str; 16] = [
    "o", "no", "b", "ae", "e", "ne", "be", "a", "s", "ns", "p", "np", "l", "ge", "le", "g",
];

/// CF, PF, ZF, SF, OF.
type Status = (bool, bool, bool, bool, bool);

/// Whether `j<cc>` jumps: the conditions of the Intel SDM's Jcc table (vol. 2A, "Jcc: Jump if
/// Condition Is Met").
fn jumps(cc: &str, (cf, pf, zf, sf, of): Status) -> bool {
    match cc {
        "o" => of,
        "no" => !of,
        "b" => cf,
        "ae" => !cf,
        "e" => zf,
        "ne" => !zf,
        "be" => cf || zf,
        "a" => !cf && !zf,
        "s" => sf,
        "ns" => !sf,
        "p" => pf,
        "np" => !pf,
        "l" => sf != of,
        "ge" => sf == of,
        "le" => zf || sf != of,
        "g" => !zf && sf == of,
        _ => panic!("{cc}: no condition code"),
    }
}

/// Each of the sixteen conditional jumps, taken and not, on the flags the function is entered
/// with (its caller's: every combination of CF, PF, ZF, SF and OF, twice) and on those of a
/// `cmp` before it (eight values against each other: equal, either side of the signed and the
/// unsigned wrap). The flags leave the function as they were at the jump.
#[test]
fn tc_dos_conditional_jumps() {
    if !alone("tc_dos_conditional_jumps") {
        return;
    }
    const VALUES: [u32; 8] = [
        0,
        1,
        2,
        0x7fff_fffe,
        0x7fff_ffff,
        0x8000_0000,
        0x8000_0001,
        0xffff_ffff,
    ];
    const CMP: &str = " after cmp";
    fn entered(k: usize) -> Status {
        let bit = |n: usize| k >> n & 1 != 0;
        (bit(0), bit(1), bit(2), bit(3), bit(4))
    }
    let mut cases = Vec::new();
    for (cc, name) in CC.iter().enumerate() {
        for cmp in [false, true] {
            let name = format!("j{name}{}", if cmp { CMP } else { " at entry" });
            let (n, body) = case(name, move |a| {
                let mut taken = a.create_label();
                if cmp {
                    a.cmp(eax, edx)?;
                }
                jcc(a, cc, taken)?;
                a.mov(ecx, 0x100)?;
                a.ret()?;
                a.set_label(&mut taken)?;
                a.mov(ecx, 0x101)?;
                a.ret()
            });
            cases.push((n, body, Vec::new()));
        }
    }
    // Per case: the runs that must not jump, and those that must.
    let seen: Mutex<BTreeMap<String, [u32; 2]>> = Mutex::new(BTreeMap::new());
    run(
        "tc_dos_conditional_jumps",
        true,
        cases,
        |k, ctx| {
            let (cf, pf, zf, sf, of) = entered(k);
            let f = &mut ctx.cpu.flags;
            f.set(Flags::CF, cf);
            f.set(Flags::PF, pf);
            f.set(Flags::ZF, zf);
            f.set(Flags::SF, sf);
            f.set(Flags::OF, of);
            ctx.cpu.regs.eax = VALUES[k % 8];
            ctx.cpu.regs.edx = VALUES[k / 8 % 8];
        },
        &|name, k, p, e| {
            let mut bad = Vec::new();
            let cc = name[1..].split(' ').next().expect("the condition code");
            let status = if name.ends_with(CMP) {
                // cmp's flags are sub's (Intel SDM vol. 2A CMP, vol. 2B SUB): CF a borrow, OF
                // a signed overflow, PF the low byte's even parity.
                let (x, y) = (p.regs[EAX], p.regs[EDX]);
                let r = x.wrapping_sub(y);
                (
                    x < y,
                    (r as u8).count_ones() % 2 == 0,
                    r == 0,
                    r >> 31 != 0,
                    (x as i32).checked_sub(y as i32).is_none(),
                )
            } else {
                entered(k)
            };
            let jump = jumps(cc, status);
            seen.lock().unwrap().entry(name.to_string()).or_default()[jump as usize] += 1;
            want(&mut bad, "ecx", e.out.regs[ECX], 0x100 | jump as u32);
            let (cf, pf, zf, sf, of) = status;
            let word = [(cf, 0), (pf, 2), (zf, 6), (sf, 7), (of, 11)]
                .iter()
                .fold(0, |w, &(on, bit)| w | (on as u32) << bit);
            want(&mut bad, "flags out", e.out.flags & 0x8c5, word);
            bad
        },
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 32, "{seen:?}");
    for (name, [stays, goes]) in seen.iter() {
        assert!(
            *stays != 0 && *goes != 0,
            "{name}: {stays} not taken, {goes} taken"
        );
    }
}

// ---- The interrupt check at loop heads.

/// A loop without calls that waits for its interrupt handler (a timer tick): the handler runs
/// at the loop's head once one is due, with the program's registers and live flags in the
/// context, and the loop sees the memory it wrote.
#[test]
fn tc_dos_loop_waits() {
    if !alone("tc_dos_loop_waits") {
        return;
    }
    run(
        "tc_dos_loop_waits",
        true,
        one(case("until the tick", |a| {
            let mut again = a.create_label();
            a.mov(ebx, dword_ptr(esi + 0x10))?;
            a.mov(ecx, 0x5000)?; // a bound: without the tick, ecx runs out
            a.int(0x60)?;
            a.set_label(&mut again)?;
            a.dec(ecx)?;
            a.js(again)?; // never
            a.cmp(ebx, dword_ptr(esi + 0x10))?;
            a.loope(again)?;
            a.mov(edx, dword_ptr(esi + 0x10))?;
            a.ret()
        })),
        none,
        &|_, _, p, e| {
            let mut bad = Vec::new();
            let t = get(&p.mem, DATA + 0x10, 4);
            want(&mut bad, "ticks", e.out.regs[EDX], t.wrapping_add(1));
            let irqs: Vec<&Call> = e.calls.iter().filter(|c| c.what == "irq").collect();
            want(&mut bad, "handler runs", irqs.len(), 1);
            if let [c] = irqs[..] {
                want(&mut bad, "ebx there", c.regs[EBX], t);
                want(&mut bad, "ecx there", c.regs[ECX], 0x5000);
                want(&mut bad, "esp there", c.regs[ESP], STACK);
            }
            // At the head's first time round: the loop's own steps after it are few.
            want(&mut bad, "ecx", e.out.regs[ECX], 0x5000 - 2);
            bad
        },
    );
}

/// The check is made every time round, not only at the entry, and doesn't disturb the loop: a
/// tick due with the third status read is served before the fourth; CF, live around the head,
/// is the program's at the handler, and what the handler changed is what the loop goes on with.
#[test]
fn tc_dos_loop_head() {
    if !alone("tc_dos_loop_head") {
        return;
    }
    run(
        "tc_dos_loop_head",
        true,
        one(case("poll 3DAh", |a| {
            let mut again = a.create_label();
            a.mov(edx, 0x3da)?;
            a.xor(edi, edi)?;
            a.mov(ecx, 6)?;
            a.stc()?;
            a.set_label(&mut again)?;
            a.adc(edi, 0)?;
            a.in_(al, dx)?;
            a.cmp(edi, 3)?; // CF while edi < 3
            a.dec(ecx)?; // CF kept
            a.jnz(again)?;
            a.ret()
        })),
        |k, ctx| ctx.cpu.regs.ebp = k as u32 % 2,
        &|_, k, _, e| {
            let mut bad = Vec::new();
            // The model: a tick before the fourth round, which toggles CF and dh when ebp = 1.
            let (mut sum, mut cf, mut at) = (0u32, true, None);
            for n in 0..6 {
                if n == 3 {
                    at = Some(cf);
                    cf ^= k % 2 == 1;
                }
                sum += cf as u32;
                cf = sum < 3;
            }
            want(&mut bad, "edi", e.out.regs[EDI], sum);
            let port = if k % 2 == 1 { 0x3da ^ 0xff00 } else { 0x3da };
            want(&mut bad, "edx", e.out.regs[EDX], port);
            let ports: Vec<&str> = e.calls.iter().map(|c| c.what).collect();
            want(
                &mut bad,
                "order",
                ports,
                vec!["in", "in", "in", "irq", "in", "in", "in"],
            );
            let irq = e.calls.iter().find(|c| c.what == "irq");
            want(&mut bad, "CF there", irq.map(|c| c.cf), at);
            want(&mut bad, "ecx there", irq.map(|c| c.regs[ECX]), Some(3));
            bad
        },
    );
}

// ---- Mode X (`vga_planar`, issue #2852).

/// Reset VGA planar registers, planes, latches, and active flag for a deterministic run.
fn reset_vga_planar(active: bool) {
    use runtime::vga_planar;
    vga_planar::with(|st| *st = vga_planar::Planar::new());
    vga_planar::ACTIVE.store(active, std::sync::atomic::Ordering::Relaxed);
    let _ = vga_planar::take_counts();
}

/// Compile one flat-DOS function with `vga_planar = true`, run it once in IR mode and once in
/// the interpreter from identical initial RAM + VGA planar state, and assert identical final
/// registers, flags, RAM slices, VGA planes, and latches.
fn check_vga_planar_case(
    tag: &str,
    body: Asm,
    active: bool,
    setup: impl Fn(&mut Context),
    check_extra: impl Fn(&Context, &[u8], [u8; 4], &crate::tests_tcexec_fns::Loaded),
) {
    use crate::tests_tcexec_fns::{
        CODE, DONE, assemble, blocks_of, diff, init, interp_until, load, out, stubs,
    };
    use crate::{front, ir, llvm};
    use runtime::vga_planar;

    let bytes = assemble(&body, CODE, tag);
    let blocks = blocks_of(&bytes, CODE, &[]);
    let refs: Vec<_> = blocks.iter().map(|(p, v)| (*p, &v[..])).collect();
    let f = front::tcfn::form_dos(CODE, &refs, false)
        .unwrap()
        .with_vga_planar(true);
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let mut ll = llvm::module_tc_dos_planar(
        &[&r],
        &|_| None,
        false,
        None,
        llvm::Addresses::Wrapping,
        true,
    );
    for (var, at) in [
        (
            "@tcir_max_depth",
            &raw const runtime::interrupt::MAX_DEPTH as usize,
        ),
        (
            "@tcir_seg_bases",
            &raw const runtime::dos::SEG_BASES as usize,
        ),
        (
            "@tcir_vga_planar_active",
            &raw const vga_planar::ACTIVE as usize,
        ),
    ] {
        ll = ll.replace(
            &format!("ptr {var}"),
            &format!("ptr inttoptr (i64 {at} to ptr)"),
        );
    }
    let Some(m) = load(&ll, &stubs(&Default::default()), tag, &[CODE]) else {
        return;
    };

    let prep = |ctx: &mut Context| {
        init(ctx, 0);
        ctx.memory.bytes[CODE as usize..][..bytes.len()].copy_from_slice(&bytes);
        let r = &mut ctx.cpu.regs;
        (r.ds, r.es, r.fs, r.gs, r.ss) = (FLAT, FLAT, FLAT, FLAT, FLAT);
        reset_vga_planar(active);
        setup(ctx);
    };

    // Compiled IR run.
    let mut cctx = crate::tests_exec::test_ctx(1);
    prep(&mut cctx);
    let c_ret = runtime::tcir::enter_dos(&mut cctx, CODE, CODE, m.fns[0]);
    assert_eq!(c_ret, DONE, "{tag}: compiled return address");
    let c_out = out(&cctx, c_ret);
    let mut c_planes = Vec::new();
    vga_planar::snapshot(&mut c_planes);
    let c_latches = vga_planar::with(|st| st.latch);
    let c_lo_ram = cctx.memory.bytes[0x9_fff0..0xa_0010].to_vec();
    let c_hi_ram = cctx.memory.bytes[0xa_fff0..0xb_0010].to_vec();

    // Interpreter run from identical starting state.
    let mut ictx = crate::tests_exec::test_ctx(1);
    prep(&mut ictx);
    interp_until(&mut ictx, CODE, 100_000, Some(DONE)).unwrap();
    let i_out = out(&ictx, DONE);
    let mut i_planes = Vec::new();
    vga_planar::snapshot(&mut i_planes);
    let i_latches = vga_planar::with(|st| st.latch);
    let i_lo_ram = ictx.memory.bytes[0x9_fff0..0xa_0010].to_vec();
    let i_hi_ram = ictx.memory.bytes[0xa_fff0..0xb_0010].to_vec();

    let d = diff(&c_out, &i_out, 0xfff);
    assert!(d.is_empty(), "{tag}: IR vs interp state diff: {d:?}");
    assert_eq!(c_planes, i_planes, "{tag}: VGA planes differ");
    assert_eq!(c_latches, i_latches, "{tag}: VGA latches differ");
    assert_eq!(c_lo_ram, i_lo_ram, "{tag}: 0x9fff0..0xa0010 RAM differs");
    assert_eq!(c_hi_ram, i_hi_ram, "{tag}: 0xafff0..0xb0010 RAM differs");
    check_extra(&cctx, &c_planes, c_latches, &m);
}

/// Mode X (`vga_planar`) 1/2/4-byte writes & reads, map mask, write modes 0/1/2/3, bit mask,
/// data rotate/ALU, read modes 0/1, and latches match the interpreter bit-for-bit (issue #2852).
#[test]
fn tc_dos_vga_planar_modes_and_widths() {
    use runtime::vga_planar::{self, PLANE_SIZE, WINDOW};
    if !alone("tc_dos_vga_planar_modes_and_widths") {
        return;
    }

    // 1. Write mode 0 + map mask + 1/2/4-byte widths + read mode 0 per plane + write mode 1 latch copy.
    let body_wm0_wm1: Asm = Box::new(|a: &mut CodeAssembler| {
        // Plane-masked 1-, 2-, and 4-byte writes to 0xA0000..0xA0008.
        a.mov(edi, WINDOW)?;
        a.mov(byte_ptr(edi), 0x11)?;
        a.mov(word_ptr(edi + 2), 0x3322)?;
        a.mov(dword_ptr(edi + 4), 0x7766_5544)?;
        // Read back 1-, 2-, and 4-byte values into eax, ebx, ecx (also loads latches).
        a.movzx(eax, byte_ptr(edi))?;
        a.movzx(ebx, word_ptr(edi + 2))?;
        a.mov(ecx, dword_ptr(edi + 4))?;
        // Store read-back values into non-VGA DATA RAM.
        a.mov(dword_ptr(esi), eax)?;
        a.mov(dword_ptr(esi + 4), ebx)?;
        a.mov(dword_ptr(esi + 8), ecx)?;
        a.ret()
    });
    check_vga_planar_case(
        "vga_wm0_widths",
        body_wm0_wm1,
        true,
        |_| {
            // Map mask = planes 0 and 2 (0b0101), read map = plane 2.
            vga_planar::set_seq(2, 0x05);
            vga_planar::set_gc(4, 2);
            // Seed plane 1 so we verify masked planes stay untouched.
            vga_planar::with(|st| {
                st.planes[1][0] = 0xaa;
                st.planes[1][4] = 0xbb;
            });
        },
        |ctx, planes, latches, m| {
            assert_eq!(ctx.memory.read::<u32>(DATA), 0x11);
            assert_eq!(ctx.memory.read::<u32>(DATA + 4), 0x3322);
            assert_eq!(ctx.memory.read::<u32>(DATA + 8), 0x7766_5544);
            // Planes 0 & 2 written; plane 1 untouched; plane 3 zero.
            for p in [0usize, 2] {
                let base = p * PLANE_SIZE;
                assert_eq!(planes[base], 0x11);
                assert_eq!(&planes[base + 2..base + 4], &[0x22, 0x33]);
                assert_eq!(&planes[base + 4..base + 8], &[0x44, 0x55, 0x66, 0x77]);
            }
            assert_eq!(planes[PLANE_SIZE], 0xaa);
            assert_eq!(planes[PLANE_SIZE + 4], 0xbb);
            assert_eq!(planes[3 * PLANE_SIZE], 0);
            // Last read was dword at 0xA0004..0xA0007 -> latches hold offset 7.
            assert_eq!(latches, [0x77, 0x00, 0x77, 0x00]);
            assert_eq!(m.extern_calls("tcir_vga_write_1"), 1);
            assert_eq!(m.extern_calls("tcir_vga_write_2"), 1);
            assert_eq!(m.extern_calls("tcir_vga_write_4"), 1);
            assert_eq!(m.extern_calls("tcir_vga_read_1"), 1);
            assert_eq!(m.extern_calls("tcir_vga_read_2"), 1);
            assert_eq!(m.extern_calls("tcir_vga_read_4"), 1);
        },
    );

    // 2. Write mode 1 (latch copy across all 4 planes in a single byte read + write),
    // including a dead read whose result is immediately overwritten (`xor eax, eax`) to prove
    // latch-loading reads are never eliminated by DCE.
    let body_latch_copy: Asm = Box::new(|a: &mut CodeAssembler| {
        a.mov(esi, WINDOW + 0x10)?;
        a.mov(edi, WINDOW + 0x20)?;
        a.mov(al, byte_ptr(esi))?; // loads all 4 latches from offset 0x10; al is unused!
        a.xor(eax, eax)?;
        a.mov(byte_ptr(edi), al)?; // write mode 1 ignores CPU byte, writes latches to 0x20
        a.ret()
    });
    check_vga_planar_case(
        "vga_wm1_latch",
        body_latch_copy,
        true,
        |_| {
            vga_planar::set_seq(2, 0x0f);
            vga_planar::set_gc(5, 0x01); // write mode 1
            vga_planar::with(|st| {
                for p in 0..4 {
                    st.planes[p][0x10] = (0xa0 + p * 0x11) as u8;
                }
            });
        },
        |_, planes, latches, _| {
            for p in 0..4 {
                let want = (0xa0 + p * 0x11) as u8;
                assert_eq!(planes[p * PLANE_SIZE + 0x20], want, "plane {p}");
                assert_eq!(latches[p], want);
            }
        },
    );

    // 3. Write mode 0 with bit mask, data rotate + XOR ALU, and Set/Reset + Read mode 1 color compare.
    let body_alu_rm1: Asm = Box::new(|a: &mut CodeAssembler| {
        a.mov(edi, WINDOW + 0x30)?;
        a.mov(al, byte_ptr(edi))?; // load latches + test read mode 1
        a.mov(byte_ptr(edi), 0x81)?; // write mode 0 with rotate=1, XOR, bit_mask=0xF0, enable_sr=0b0010
        a.mov(bl, byte_ptr(edi))?; // read mode 1 result after write
        a.ret()
    });
    check_vga_planar_case(
        "vga_wm0_alu_rm1",
        body_alu_rm1,
        true,
        |_| {
            vga_planar::set_seq(2, 0x0f);
            vga_planar::set_gc(0, 0x02); // set/reset: plane 1 = 1
            vga_planar::set_gc(1, 0x02); // enable set/reset on plane 1
            vga_planar::set_gc(2, 0x05); // color compare = 0b0101
            vga_planar::set_gc(3, (3 << 3) | 1); // XOR with latch, rotate right by 1
            vga_planar::set_gc(5, 0x08); // read mode 1, write mode 0
            vga_planar::set_gc(7, 0x0f); // color don't care = all 4 planes
            vga_planar::set_gc(8, 0xf0); // bit mask = high nibble only
            vga_planar::with(|st| {
                st.planes[0][0x30] = 0x55;
                st.planes[1][0x30] = 0x0f;
                st.planes[2][0x30] = 0x55;
                st.planes[3][0x30] = 0x00;
            });
        },
        |_, _, _, _| {},
    );

    // 4. Write modes 2 and 3.
    for (tag, gc5) in [("vga_wm2", 0x02u8), ("vga_wm3", 0x03u8)] {
        let body: Asm = Box::new(|a: &mut CodeAssembler| {
            a.mov(edi, WINDOW + 0x40)?;
            a.mov(al, byte_ptr(edi))?;
            a.mov(byte_ptr(edi), 0xaa)?;
            a.ret()
        });
        check_vga_planar_case(
            tag,
            body,
            true,
            move |_| {
                vga_planar::set_seq(2, 0x0f);
                vga_planar::set_gc(0, 0x0a); // set/reset
                vga_planar::set_gc(3, 0);
                vga_planar::set_gc(5, gc5);
                vga_planar::set_gc(8, 0x3c);
                vga_planar::with(|st| {
                    for p in 0..4 {
                        st.planes[p][0x40] = (0x10 + p * 0x20) as u8;
                    }
                });
            },
            |_, _, _, _| {},
        );
    }
}

/// Fast-path non-VGA RAM, inactive (`ACTIVE == 0`) fast-path, and unaligned boundary accesses
/// straddling `0x9FFFF`/`0xA0000` and `0xAFFFF`/`0xB0000` (issue #2852).
#[test]
fn tc_dos_vga_planar_fast_path_and_boundaries() {
    use runtime::vga_planar::{self, PLANE_SIZE, WINDOW};
    if !alone("tc_dos_vga_planar_fast_path_and_boundaries") {
        return;
    }

    // 1. Non-VGA RAM while active=true: zero VGA helper calls, exact match.
    let body_ram: Asm = Box::new(|a: &mut CodeAssembler| {
        a.mov(dword_ptr(esi), 0x1234_5678)?;
        a.mov(word_ptr(esi + 4), 0x9abc)?;
        a.mov(byte_ptr(esi + 6), 0xde)?;
        a.mov(eax, dword_ptr(esi))?;
        a.movzx(ebx, word_ptr(esi + 4))?;
        a.movzx(ecx, byte_ptr(esi + 6))?;
        a.ret()
    });
    check_vga_planar_case(
        "vga_ram_fast",
        body_ram,
        true,
        |_| {},
        |_, _, _, m| {
            for helper in [
                "tcir_vga_read_1",
                "tcir_vga_read_2",
                "tcir_vga_read_4",
                "tcir_vga_write_1",
                "tcir_vga_write_2",
                "tcir_vga_write_4",
            ] {
                assert_eq!(m.extern_calls(helper), 0, "RAM access called {helper}");
            }
        },
    );

    // 2. VGA window when active=false (chained mode 13h): direct %mem fast path, zero VGA calls.
    let body_inactive: Asm = Box::new(|a: &mut CodeAssembler| {
        a.mov(edi, WINDOW)?;
        a.mov(dword_ptr(edi), 0xdead_beefu32 as i32)?;
        a.mov(eax, dword_ptr(edi))?;
        a.ret()
    });
    check_vga_planar_case(
        "vga_inactive_fast",
        body_inactive,
        false,
        |_| {},
        |ctx, _, _, m| {
            assert_eq!(ctx.cpu.regs.eax, 0xdead_beef);
            assert_eq!(ctx.memory.read::<u32>(WINDOW), 0xdead_beef);
            assert_eq!(m.extern_calls("tcir_vga_read_4"), 0);
            assert_eq!(m.extern_calls("tcir_vga_write_4"), 0);
        },
    );

    // 3. Straddling accesses at 0x9FFFF/0xA0000 and 0xAFFFF/0xB0000, plus just-outside neighbors.
    let body_boundaries: Asm = Box::new(|a: &mut CodeAssembler| {
        // Just outside low edge (plain RAM only).
        a.mov(edi, 0x9_fffc)?;
        a.mov(dword_ptr(edi), 0x1122_3344)?;
        // 2-byte straddling 0x9FFFF..0xA0000.
        a.mov(edi, 0x9_ffff)?;
        a.mov(word_ptr(edi), 0xaa55)?;
        a.movzx(eax, word_ptr(edi))?;
        // 4-byte straddling 0x9FFFD..0xA0000.
        a.mov(edi, 0x9_fffd)?;
        a.mov(dword_ptr(edi), 0xccbb_a988u32 as i32)?;
        a.mov(ebx, dword_ptr(edi))?;
        // 2-byte straddling 0xAFFFF..0xB0000.
        a.mov(edi, 0xa_ffff)?;
        a.mov(word_ptr(edi), 0x7766)?;
        a.movzx(ecx, word_ptr(edi))?;
        // 4-byte straddling 0xAFFFD..0xB0000.
        a.mov(edi, 0xa_fffd)?;
        a.mov(dword_ptr(edi), 0xee44_3322u32 as i32)?;
        a.mov(edx, dword_ptr(edi))?;
        // Just outside high edge (plain RAM only).
        a.mov(edi, 0xb_0004)?;
        a.mov(dword_ptr(edi), 0x5566_7788)?;
        a.ret()
    });
    check_vga_planar_case(
        "vga_boundaries",
        body_boundaries,
        true,
        |ctx| {
            vga_planar::set_seq(2, 0x03); // planes 0 and 1
            vga_planar::set_gc(4, 1); // read from plane 1
            for a in (0x9_fff0..0xa_0010).chain(0xa_fff0..0xb_0010) {
                ctx.memory.bytes[a as usize] = 0;
            }
        },
        |ctx, planes, _, _| {
            // Byte at 0xA0000 (offset 0) got 0xCC in planes 0 & 1, NOT in plain RAM 0xA0000.
            assert_eq!(planes[0], 0xcc);
            assert_eq!(planes[PLANE_SIZE], 0xcc);
            assert_eq!(planes[2 * PLANE_SIZE], 0);
            assert_eq!(ctx.memory.bytes[0xa_0000], 0);
            // Low RAM 0x9FFFD..=0x9FFFF got 0x88, 0xA9, 0xBB.
            assert_eq!(&ctx.memory.bytes[0x9_fffd..0xa_0000], &[0x88, 0xa9, 0xbb]);
            // High edge: 0xAFFFD..=0xAFFFF in planes 0 & 1 got 0x22, 0x33, 0x44; 0xB0000 RAM got 0xEE.
            assert_eq!(&planes[0xfffd..0x10000], &[0x22, 0x33, 0x44]);
            assert_eq!(ctx.memory.bytes[0xb_0000], 0xee);
            assert_eq!(ctx.cpu.regs.ebx, 0xccbb_a988);
            assert_eq!(ctx.cpu.regs.edx, 0xee44_3322);
        },
    );
}

/// `rep stosb`/`rep stosd` and `rep movsb`/`rep movsd` targeting or reading `0xA0000` in both
/// directions (`cld` and `std`) match the interpreter bit-for-bit under `vga_planar` (issue #2852).
#[test]
fn tc_dos_vga_planar_rep_string_ops() {
    use runtime::vga_planar::{self, PLANE_SIZE, WINDOW};
    if !alone("tc_dos_vga_planar_rep_string_ops") {
        return;
    }

    // 1. `rep stosb` forward + `rep stosd` backward into 0xA0000, then `rep movsb` RAM -> VGA
    // and VGA -> RAM.
    let body_rep: Asm = Box::new(|a: &mut CodeAssembler| {
        // rep stosb: 6 bytes at 0xA0000 = 0x5A (DF = 0).
        a.cld()?;
        a.mov(edi, WINDOW)?;
        a.mov(al, 0x5a)?;
        a.mov(ecx, 6)?;
        a.rep().stosb()?;
        // rep stosd: 2 dwords backward from 0xA0014 down to 0xA0010 (DF = 1).
        a.std()?;
        a.mov(edi, WINDOW + 0x14)?;
        a.mov(eax, 0x4433_2211)?;
        a.mov(ecx, 2)?;
        a.rep().stosd()?;
        // rep movsb: 8 bytes RAM (DATA) -> VGA (0xA0020) forward.
        a.cld()?;
        a.mov(esi, DATA)?;
        a.mov(edi, WINDOW + 0x20)?;
        a.mov(ecx, 8)?;
        a.rep().movsb()?;
        // rep movsb: 8 bytes VGA (0xA0020) -> RAM (DATA + 0x40) forward.
        a.mov(esi, WINDOW + 0x20)?;
        a.mov(edi, DATA + 0x40)?;
        a.mov(ecx, 8)?;
        a.rep().movsb()?;
        a.ret()
    });
    check_vga_planar_case(
        "vga_rep_ops",
        body_rep,
        true,
        |ctx| {
            vga_planar::set_seq(2, 0x09); // planes 0 and 3
            vga_planar::set_gc(4, 3); // read plane 3
            for i in 0..8u32 {
                ctx.memory.write::<u8>(DATA + i, (0x80 + i * 3) as u8);
                ctx.memory.write::<u8>(DATA + 0x40 + i, 0);
            }
        },
        |ctx, planes, _, _| {
            // Check planes 0 & 3 received all writes, plane 1 untouched.
            for p in [0usize, 3] {
                let base = p * PLANE_SIZE;
                assert_eq!(&planes[base..base + 6], &[0x5a; 6]);
                assert_eq!(
                    &planes[base + 0x10..base + 0x18],
                    &[0x11, 0x22, 0x33, 0x44, 0x11, 0x22, 0x33, 0x44]
                );
                for i in 0..8usize {
                    assert_eq!(planes[base + 0x20 + i], (0x80 + i * 3) as u8);
                }
            }
            assert_eq!(&planes[PLANE_SIZE..PLANE_SIZE + 0x28], &[0; 0x28]);
            // VGA -> RAM copy read plane 3 into DATA + 0x40..0x48.
            for i in 0..8u32 {
                assert_eq!(ctx.memory.read::<u8>(DATA + 0x40 + i), (0x80 + i * 3) as u8);
            }
        },
    );

    // 2. VGA -> VGA latch-blit via `rep movsb` in write mode 1 (classic Mode X screen scroll).
    let body_scroll: Asm = Box::new(|a: &mut CodeAssembler| {
        a.cld()?;
        a.mov(esi, WINDOW + 0x100)?;
        a.mov(edi, WINDOW + 0x200)?;
        a.mov(ecx, 16)?;
        a.rep().movsb()?;
        a.ret()
    });
    check_vga_planar_case(
        "vga_rep_latch_scroll",
        body_scroll,
        true,
        |_| {
            vga_planar::set_seq(2, 0x0f);
            vga_planar::set_gc(5, 0x01); // write mode 1 (4-plane latch copy)
            vga_planar::with(|st| {
                for p in 0..4 {
                    for i in 0..16 {
                        st.planes[p][0x100 + i] = ((p << 6) | i) as u8;
                    }
                }
            });
        },
        |_, planes, _, _| {
            for p in 0..4 {
                for i in 0..16 {
                    assert_eq!(
                        planes[p * PLANE_SIZE + 0x200 + i],
                        ((p << 6) | i) as u8,
                        "plane {p} byte {i}"
                    );
                }
            }
        },
    );
}

/// H216: combined compiled + stepped flat-DOS `fincstp` execution.
/// - Lone `fincstp` steps cleanly after compiled `fld`s and pops 1.
/// - Compiled paired `ffree st(0); fincstp` followed by a stepped `fincstp` pops 2.
/// - Unpaired `ffree st(0); ffree st(1); fincstp; fincstp` is refused aloud by both
///   `form_dos_steps` and `form_steps` instead of over-popping 3.
#[test]
fn tc_dos_fincstp_compiled_and_stepped() {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use crate::tests_tcexec_fns::{CODE, assemble, blocks_of, init, load, stubs};
    use crate::{front, ir, llvm};
    use runtime::{Context, FuncFn};

    if !alone("tc_dos_fincstp_compiled_and_stepped") {
        return;
    }

    type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;
    thread_local! {
        static FNS: RefCell<HashMap<u32, (u32, TFn)>> = RefCell::default();
    }
    fn enter_entry(ctx: &mut Context, entry: u32) -> u32 {
        let (func, t) = FNS.with_borrow(|f| f[&entry]);
        runtime::tcir::enter(ctx, entry, func, t)
    }

    let run_case = |tag: &str, body: Asm, expect: &[f64]| {
        let bytes = assemble(&body, CODE, tag);
        let all: Vec<_> = blocks_of(&bytes, CODE, &[])
            .into_iter()
            .flat_map(|(_, v)| v)
            .collect();
        let mut stepped = HashSet::new();
        let mut splits = Vec::new();
        for (k, i) in all.iter().enumerate() {
            let prev = k.checked_sub(1).map(|p| &all[p]);
            if !front::tcfn::lowers_dos(i, prev) {
                stepped.insert(i.ip32());
                splits.push(i.next_ip32());
            }
        }
        assert!(
            !stepped.is_empty(),
            "{tag}: expected at least one stepped fincstp"
        );
        let blocks = blocks_of(&bytes, CODE, &splits);
        let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
        let f = front::tcfn::form_dos_steps(CODE, &refs, false, stepped)
            .unwrap_or_else(|e| panic!("{tag}: form_dos_steps failed: {e:?}"));
        let r = front::tcfn::lower(&f).0;
        ir::verify(&r).unwrap();
        llvm::tc_check(&r).unwrap();
        let ll = llvm::module_tc_target(&[&r], &|_| None, false);
        let Some(m) = load(&ll, &stubs(&Default::default()), tag, &[CODE]) else {
            return;
        };
        let t = m.fns[0];
        let mut entries: Vec<(u32, FuncFn)> = Vec::new();
        FNS.with_borrow_mut(|map| {
            map.clear();
            for &(pc, _) in &blocks {
                map.insert(pc, (CODE, t));
                entries.push((pc, enter_entry as FuncFn));
            }
        });
        entries.sort_by_key(|&(pc, _)| pc);
        let entries: &'static [(u32, FuncFn)] = Box::leak(entries.into_boxed_slice());

        let mut ctx = Context::new(
            runtime::CPU::default(),
            0,
            0,
            runtime::Memory::leak_new(1 << 20),
            runtime::CodeMap::EMPTY,
            runtime::CodeMap::made(entries),
        );
        init(&mut ctx, 0);
        ctx.memory[CODE..][..bytes.len()].copy_from_slice(&bytes);
        runtime::interp_api::add_code_range(CODE, CODE + bytes.len() as u32, true);
        let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, t);
        assert_eq!(ret, DONE, "{tag}: return address");
        assert_eq!(ctx.cpu.fpu.st_top, 8, "{tag}: x87 stack must end empty");
        for (k, &want) in expect.iter().enumerate() {
            let got = ctx.memory.read::<f64>(DATA + (k as u32) * 8);
            assert_eq!(got, want, "{tag}: stored slot {k}");
        }
    };

    // 1. Compiled `fld`s + stepped lone `fincstp` + compiled `fstp`s: pops exactly 1.
    run_case(
        "dos_lone_fincstp",
        Box::new(|a: &mut CodeAssembler| {
            a.fld1()?;
            a.fld1()?;
            a.fadd_2(st0, st1)?; // 2.0, 1.0
            a.fld1()?;
            a.fadd_2(st0, st1)?; // 3.0, 2.0, 1.0
            a.fincstp()?; // stepped: pops 3.0
            a.fstp(qword_ptr(esi))?;
            a.fstp(qword_ptr(esi + 8))?;
            a.ret()
        }),
        &[2.0, 1.0],
    );

    // 2. Compiled paired `ffree st(0); fincstp` + stepped `fincstp`: pops exactly 2.
    run_case(
        "dos_paired_then_lone_fincstp",
        Box::new(|a: &mut CodeAssembler| {
            a.fld1()?;
            a.fld1()?;
            a.fadd_2(st0, st1)?; // 2.0, 1.0
            a.fld1()?;
            a.fadd_2(st0, st1)?; // 3.0, 2.0, 1.0
            a.ffree(st0)?;
            a.fincstp()?; // paired: compiled (pops 3.0)
            a.fincstp()?; // lone: stepped (pops 2.0)
            a.fstp(qword_ptr(esi))?;
            a.ret()
        }),
        &[1.0],
    );

    // 3. Unpaired `ffree st(0); ffree st(1); fincstp; fincstp`: must be refused aloud in both
    //    flat DOS and 32-bit Windows so the interpreter runs the whole function (pops 2, never 3).
    let bad_asm: Asm = Box::new(|a: &mut CodeAssembler| {
        a.ffree(st0)?;
        a.ffree(st1)?;
        a.fincstp()?;
        a.fincstp()?;
        a.ret()
    });
    let bad = assemble(&bad_asm, CODE, "dos_unpaired_ffree_fincstp");
    let all: Vec<_> = blocks_of(&bad, CODE, &[])
        .into_iter()
        .flat_map(|(_, v)| v)
        .collect();
    let stepped: HashSet<u32> = all
        .iter()
        .enumerate()
        .filter(|&(k, i)| !front::tcfn::lowers_dos(i, k.checked_sub(1).map(|p| &all[p])))
        .map(|(_, i)| i.ip32())
        .collect();
    let splits: Vec<u32> = all
        .iter()
        .filter(|i| stepped.contains(&i.ip32()))
        .map(|i| i.next_ip32())
        .collect();
    let blocks = blocks_of(&bad, CODE, &splits);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let err_dos = front::tcfn::form_dos_steps(CODE, &refs, false, stepped.clone())
        .err()
        .expect("flat DOS must refuse unpaired ffree st(0) + stepped fincstp");
    assert_eq!(err_dos.why, "unpaired fincstp with ffree st(0)");
    let err_win = front::tcfn::form_steps(CODE, &refs, stepped)
        .err()
        .expect("Win32 must refuse unpaired ffree st(0) + stepped fincstp");
    assert_eq!(err_win.why, "unpaired fincstp with ffree st(0)");
}

/// Compiled flat-DOS `verr`/`verw` followed by `jz`/`jnz` (H519): compiled code hands off to
/// the interpreter step for `verr`/`verw`, resumes compiled code at the branch with exact ZF
/// and preserved CF, and branches identically to the DOS descriptor table.
#[test]
fn tc_dos_verr_verw_compiled_branch() {
    use std::cell::RefCell;
    use std::collections::{HashMap, HashSet};

    use runtime::FuncFn;

    use crate::tests_tcexec_fns::{CODE, assemble, blocks_of, init, load, stubs};
    use crate::{front, ir, llvm};

    if !alone("tc_dos_verr_verw_compiled_branch") {
        return;
    }

    type TFn = unsafe extern "C-unwind" fn(*mut u8, *mut u8, u32) -> u64;
    thread_local! {
        static FNS: RefCell<HashMap<u32, (u32, TFn)>> = RefCell::default();
    }
    fn enter_entry(ctx: &mut Context, entry: u32) -> u32 {
        let (func, t) = FNS.with_borrow(|f| f[&entry]);
        runtime::tcir::enter(ctx, entry, func, t)
    }

    let body: Asm = Box::new(|a: &mut CodeAssembler| {
        let mut unreadable = a.create_label();
        let mut after_verr = a.create_label();
        let mut unwritable = a.create_label();
        let mut done = a.create_label();
        a.stc()?;
        a.verr(dx)?;
        a.setc(cl)?; // CF must survive the stepped verr
        a.jnz(unreadable)?; // ZF=0 => unreadable
        a.mov(eax, 1)?;
        a.jmp(after_verr)?;
        a.set_label(&mut unreadable)?;
        a.mov(eax, 2)?;
        a.set_label(&mut after_verr)?;
        a.clc()?;
        a.verw(dx)?;
        a.setc(ch)?; // CF=0 must survive the stepped verw
        a.jz(unwritable)?; // ZF=1 => writable (jump taken); invert test to exercise both jz and jnz
        a.mov(ebx, 20)?;
        a.jmp(done)?;
        a.set_label(&mut unwritable)?;
        a.mov(ebx, 10)?;
        a.set_label(&mut done)?;
        a.ret()
    });

    let bytes = assemble(&body, CODE, "dos_verr_verw_branch");
    let all: Vec<_> = blocks_of(&bytes, CODE, &[])
        .into_iter()
        .flat_map(|(_, v)| v)
        .collect();
    let mut stepped = HashSet::new();
    let mut splits = Vec::new();
    for (k, i) in all.iter().enumerate() {
        let prev = k.checked_sub(1).map(|p| &all[p]);
        if !front::tcfn::lowers_dos(i, prev) {
            stepped.insert(i.ip32());
            splits.push(i.next_ip32());
        }
    }
    assert_eq!(stepped.len(), 2, "expected verr and verw to be stepped");
    let blocks = blocks_of(&bytes, CODE, &splits);
    let refs: Vec<_> = blocks.iter().map(|(pc, v)| (*pc, &v[..])).collect();
    let f = front::tcfn::form_dos_steps(CODE, &refs, false, stepped)
        .unwrap_or_else(|e| panic!("form_dos_steps failed: {e:?}"));
    let r = front::tcfn::lower(&f).0;
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let ll = llvm::module_tc_target(&[&r], &|_| None, false);
    let Some(m) = load(&ll, &stubs(&Default::default()), "dos_verr_verw", &[CODE]) else {
        return;
    };
    let t = m.fns[0];
    let mut entries: Vec<(u32, FuncFn)> = Vec::new();
    FNS.with_borrow_mut(|map| {
        map.clear();
        for &(pc, _) in &blocks {
            map.insert(pc, (CODE, t));
            entries.push((pc, enter_entry as FuncFn));
        }
    });
    entries.sort_by_key(|&(pc, _)| pc);
    let entries: &'static [(u32, FuncFn)] = Box::leak(entries.into_boxed_slice());

    let mut ctx = Context::new(
        runtime::CPU::default(),
        0,
        0,
        runtime::Memory::leak_new(1 << 20),
        runtime::CodeMap::EMPTY,
        runtime::CodeMap::made(entries),
    );
    ctx.memory[CODE..][..bytes.len()].copy_from_slice(&bytes);
    runtime::interp_api::add_code_range(CODE, CODE + bytes.len() as u32, true);

    let cases = [
        ("writable data", SEL_ES, 1u32, 10u32),
        ("read-only data", SEL_DATA_RO, 1, 20),
        ("readable code", SEL_CODE_RO, 1, 20),
        ("conforming ring-0 code", SEL_CONF_CODE, 1, 20),
        ("ring-0 non-conforming data", SEL_RING0, 2, 20),
        ("32-bit call gate", SEL_CALLGATE, 2, 20),
        ("32-bit TSS", SEL_TSS32, 2, 20),
        ("unallocated", SEL_GS, 2, 20),
        ("null", 0u16, 2, 20),
    ];
    for (what, sel, want_eax, want_ebx) in cases {
        init(&mut ctx, 0);
        ctx.cpu.regs.edx = 0x1234_0000 | sel as u32;
        ctx.cpu.regs.ecx = 0x5555_ffff;
        let ret = runtime::tcir::enter(&mut ctx, CODE, CODE, t);
        assert_eq!(ret, DONE, "{what}: return address");
        assert_eq!(ctx.cpu.regs.eax, want_eax, "{what}: verr branch");
        assert_eq!(ctx.cpu.regs.ebx, want_ebx, "{what}: verw branch");
        assert_eq!(ctx.cpu.regs.ecx & 0xffff, 0x0001, "{what}: CF preserved");
    }
}

/// Compiled flat-DOS `lar` and `lsl` enforce privilege and system-descriptor type lists
/// (Intel SDM vol. 2A Tables 3-54 and 3-56; H519).
#[test]
fn tc_dos_lar_lsl_rights() {
    if !alone("tc_dos_lar_lsl_rights") {
        return;
    }
    const SELS: [u16; 7] = [
        SEL_ES,
        SEL_RING0,
        SEL_CALLGATE,
        SEL_TSS32,
        SEL_CONF_CODE,
        SEL_GS,
        0,
    ];
    let body = case("lar and lsl rights", |a| {
        a.cmp(eax, eax)?; // ZF=1 before lar
        a.db(&[0x0f, 0x02, 0xc1])?; // lar eax, ecx
        a.sete(byte_ptr(esi + 0x40))?;
        a.cmp(edx, edx)?; // ZF=1 before lsl
        a.db(&[0x0f, 0x03, 0xd1])?; // lsl edx, ecx
        a.sete(byte_ptr(esi + 0x41))?;
        a.ret()
    });
    run(
        "tc_dos_lar_lsl_rights",
        false,
        one(body),
        |k, ctx| {
            ctx.cpu.regs.ecx = SELS[k % SELS.len()] as u32;
        },
        &|_, k, p, e| {
            let mut bad = Vec::new();
            let sel = SELS[k % SELS.len()];
            let (want_lar, want_lsl): (Option<u32>, Option<u32>) = match sel {
                SEL_ES => (Some(0x00c0_f200), Some(0xffff_ffff)),
                SEL_RING0 => (None, None),
                SEL_CALLGATE => (Some(0x0000_ec00), None),
                SEL_TSS32 => (Some(0x0000_e900), Some(0x0000_0067)),
                SEL_CONF_CODE => (Some(0x00c0_9e00), Some(0xffff_ffff)),
                _ => (None, None),
            };
            want(
                &mut bad,
                "eax (lar)",
                e.out.regs[EAX],
                want_lar.unwrap_or(p.regs[EAX]),
            );
            want(
                &mut bad,
                "edx (lsl)",
                e.out.regs[EDX],
                want_lsl.unwrap_or(p.regs[EDX]),
            );
            want(
                &mut bad,
                "lar ZF",
                e.mem(DATA + 0x40, 1),
                u32::from(want_lar.is_some()),
            );
            want(
                &mut bad,
                "lsl ZF",
                e.mem(DATA + 0x41, 1),
                u32::from(want_lsl.is_some()),
            );
            bad
        },
    );
}
