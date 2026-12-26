//! An instruction that faults on its memory leaves the registers and flags as they were (Intel
//! SDM vol. 3A 6.5: a fault restores the state from before the instruction), so that a handler
//! that repairs the page can run it again (deusex-web issue 3150). Each instruction runs once on
//! a page it may not use, in a process of its own; the signal handler there reads the state.

use super::isa::step;
use crate::{CPU, Context, Flags, Memory, Regs};
use std::ffi::c_void;
use std::sync::atomic::{AtomicPtr, Ordering};

unsafe extern "C" {
    fn mprotect(addr: *mut c_void, len: usize, prot: i32) -> i32;
    fn signal(sig: i32, handler: usize) -> usize;
    fn _exit(status: i32) -> !;
}

const PAGE: u32 = 0x1000;
/// No access at all, and one that only loads: a read-modify-write faults at its store.
const NONE: i32 = 0;
const READ: i32 = 1;
const SIGSEGV: i32 = 11;
const CHILD: &str = "THESEUS_TEST_FAULT_STATE";

struct Case {
    name: &'static str,
    code: &'static [u8],
    prot: i32,
    /// The registers it uses, for the page at the second argument. The others hold a value of
    /// their own; esp and ebp are in the memory below the page.
    regs: fn(&mut Regs, u32),
}

const fn case(
    name: &'static str,
    code: &'static [u8],
    prot: i32,
    regs: fn(&mut Regs, u32),
) -> Case {
    Case {
        name,
        code,
        prot,
        regs,
    }
}

const CASES: &[Case] = &[
    case("push eax", &[0x50], NONE, |r, p| r.esp = p + 4),
    // Three dwords go above the page.
    case("pushad", &[0x60], NONE, |r, p| r.esp = p + PAGE + 12),
    case("pop [ebx]", &[0x8f, 0x03], NONE, |r, p| r.ebx = p),
    // The address is formed with esp after the pop.
    case("pop [esp+32]", &[0x8f, 0x44, 0x24, 0x20], NONE, |r, p| {
        r.esp = p - 0x24
    }),
    case("leave", &[0xc9], NONE, |r, p| r.ebp = p),
    // Three dwords come from below the page.
    case("popad", &[0x61], NONE, |r, p| r.esp = p - 12),
    case("enter 8, 0", &[0xc8, 8, 0, 0], NONE, |r, p| r.esp = p + 4),
    // Its first push succeeds, then the outer frame's pointer can't be read.
    case("enter 8, 2", &[0xc8, 8, 0, 2], NONE, |r, p| r.ebp = p + 4),
    case("add [ebx], ecx", &[0x01, 0x0b], READ, |r, p| r.ebx = p),
    case("add [ebx], ecx: load", &[0x01, 0x0b], NONE, |r, p| {
        r.ebx = p
    }),
    case("adc [ebx], ecx", &[0x11, 0x0b], READ, |r, p| r.ebx = p),
    case("inc [ebx]", &[0xff, 0x03], READ, |r, p| r.ebx = p),
    case("shl [ebx], 3", &[0xc1, 0x23, 3], READ, |r, p| r.ebx = p),
    case(
        "shrd [ebx], ecx, 4",
        &[0x0f, 0xac, 0x0b, 4],
        READ,
        |r, p| r.ebx = p,
    ),
    // eax holds what is in memory, so ecx is stored.
    case("cmpxchg [ebx], ecx", &[0x0f, 0xb1, 0x0b], READ, |r, p| {
        (r.ebx, r.eax) = (p, IN_PAGE)
    }),
    case("bts [ebx], ecx", &[0x0f, 0xab, 0x0b], READ, |r, p| {
        r.ebx = p
    }),
    case("bts [ebx], 5", &[0x0f, 0xba, 0x2b, 5], READ, |r, p| {
        r.ebx = p
    }),
    case("xadd [ebx], ecx", &[0x0f, 0xc1, 0x0b], READ, |r, p| {
        r.ebx = p
    }),
    // The environment goes below the page, the registers onto it.
    case("fnsave [ebx]", &[0xdd, 0x33], NONE, |r, p| r.ebx = p - 28),
    case("fnsave [ebx], 16-bit", &[0x66, 0xdd, 0x33], NONE, |r, p| {
        r.ebx = p - 14
    }),
];

/// Every dword of the page: bits 1 and 5 are clear, so bts changes CF.
const IN_PAGE: u32 = 5;

/// Everything an instruction could have changed but the memory.
fn state(cpu: &CPU) -> String {
    let f = &cpu.fpu;
    let m = &cpu.mmx;
    format!(
        "{:x?} flags {:x} fpu {:x?} top {} cc {:x} control {:x} occupied {:x} {} {} {:x} mmx {:x?} mxcsr {:x}",
        cpu.regs,
        cpu.flags.bits(),
        f.st.map(f64::to_bits),
        f.st_top,
        f.cc,
        f.control,
        f.occupied,
        f.ring,
        f.mmx_mode,
        f.mmx_dirty,
        [m.mm0, m.mm1, m.mm2, m.mm3, m.mm4, m.mm5, m.mm6, m.mm7],
        cpu.mxcsr,
    )
}

/// Runs each case whose name starts with one of `what` in a process of its own.
fn unchanged(what: &[&str]) {
    let name = concat!(module_path!(), "::faulting_child");
    let name = name.split_once("::").map_or(name, |(_, n)| n);
    let mut wrong = String::new();
    let mut ran = 0;
    let named = |c: &&Case| what.iter().any(|w| c.name.starts_with(w));
    for c in CASES.iter().filter(named) {
        ran += 1;
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
                name,
            ])
            .env(CHILD, c.name);
        let o = super::tests_child::output(&mut child, name, std::time::Duration::from_secs(60));
        let text = String::from_utf8_lossy(&o.stdout) + String::from_utf8_lossy(&o.stderr);
        let line = |tag: &str| text.lines().find_map(|l| l.strip_prefix(tag));
        let (Some(7), Some(before), Some(after)) =
            (o.status.code(), line("BEFORE "), line("FAULT "))
        else {
            panic!("{}: no fault: {}: {text}", c.name, o.status);
        };
        if before != after {
            wrong += &format!("{}\n  before {before}\n  fault  {after}\n", c.name);
        }
    }
    assert!(ran >= what.len(), "a case of {what:?} is missing");
    assert!(
        wrong.is_empty(),
        "the fault left another state than before the instruction:\n{wrong}"
    );
}

#[test]
fn push() {
    unchanged(&["push"]);
}

#[test]
fn pop_to_memory() {
    unchanged(&["pop ["]);
}

#[test]
fn leave() {
    unchanged(&["leave"]);
}

#[test]
fn popad() {
    unchanged(&["popad"]);
}

#[test]
fn enter() {
    unchanged(&["enter"]);
}

#[test]
fn read_modify_write() {
    unchanged(&["add", "adc", "inc", "shl", "shrd", "cmpxchg"]);
}

#[test]
fn bts() {
    unchanged(&["bts"]);
}

#[test]
fn xadd() {
    unchanged(&["xadd"]);
}

#[test]
fn fnsave() {
    unchanged(&["fnsave"]);
}

static FAULTING: AtomicPtr<Context> = AtomicPtr::new(std::ptr::null_mut());

extern "C" fn on_fault(_: i32) {
    // Safety: `faulting_child`'s context, which outlives the process's one faulting instruction.
    let ctx = unsafe { &*FAULTING.load(Ordering::Relaxed) };
    println!("\nFAULT {}", state(&ctx.cpu));
    unsafe { _exit(7) }
}

#[test]
#[ignore = "the tests above run it, with a case's name"]
fn faulting_child() {
    let Ok(what) = std::env::var(CHILD) else {
        return;
    };
    let c = CASES.iter().find(|c| c.name == what).expect("a case");
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(1 << 20),
        crate::CodeMap::EMPTY,
        crate::CodeMap::EMPTY,
    );
    let host = &mut ctx.memory[0x5_0000..][0] as *mut u8 as usize;
    let page = 0x5_0000 + (host.wrapping_neg() as u32 & (PAGE - 1)) + PAGE;
    let i =
        iced_x86::Decoder::with_ip(32, c.code, 0x1_2000, iced_x86::DecoderOptions::NONE).decode();

    let mut cpu = CPU::default();
    let r = &mut cpu.regs;
    (r.eax, r.ecx, r.edx, r.ebx) = (0x1111, 0x21, 0x3333, 0x4444);
    (r.esi, r.edi, r.esp, r.ebp) = (0x5555, 0x6666, page - 0x200, page - 0x100);
    (c.regs)(r, page);
    cpu.flags = Flags::CF | Flags::PF | Flags::AF | Flags::ZF | Flags::SF | Flags::OF;
    cpu.fpu.push(1.5);
    cpu.fpu.push(-2.25);
    // The exceptions unmasked: fnsave's environment part masks them.
    cpu.fpu.set_control(0x0240);

    // With the page open it runs through and changes the state, so that only the page can stop
    // it below.
    let fill = |ctx: &mut Context| {
        for at in (page - PAGE..page + 2 * PAGE).step_by(4) {
            ctx.memory.write::<u32>(at, IN_PAGE);
        }
    };
    let before = state(&cpu);
    fill(&mut ctx);
    ctx.cpu = cpu.clone();
    step(&mut ctx, &i);
    assert_ne!(state(&ctx.cpu), before, "{what} changes the state");

    fill(&mut ctx);
    ctx.cpu = cpu;
    println!("\nBEFORE {before}");
    FAULTING.store(&mut ctx, Ordering::Relaxed);
    let at = &mut ctx.memory[page..][0] as *mut u8 as *mut c_void;
    unsafe {
        signal(SIGSEGV, on_fault as *const () as usize);
        assert_eq!(mprotect(at, PAGE as usize, c.prot), 0);
    }
    step(&mut ctx, &i);
    println!("{what} ran through");
}
