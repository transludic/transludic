//! A loop whose body calls an x87 helper once: the loop's module has a copy of the helper's
//! fixed-stack body (codex 37330ce33, llvm_leaf.rs `loop_primary`). The helper's other bodies are
//! only in its own module, so the copy can't start over in one of them (deusex-web issue 2949).
//! The copy's name is its own: a call through a register that a profile predicts to go to the
//! same helper has a checking helper of another name (codex 6b48c018b, issue 2965).

use std::collections::BTreeSet;

use iced_x86::code_asm::*;
use runtime::{CPU, Context, Memory};

use crate::tests_exec::{Asm, case};
use crate::tests_tcexec_fns::{
    CODE, DATA, DONE, SPAN, STACK, check_linked_call, install_leaf, load_modules, stubs,
};
use crate::{ir, llvm};

const TARGET: u32 = CODE + SPAN;
const NEXT: u32 = TARGET + SPAN;
/// The two arrays of the helper with a planned loop.
const FROM: u32 = DATA + 0x40;
const TO: u32 = DATA + 0x80;
/// Where the caller's call through a register finds the helper's address.
const POINTER: u32 = DATA + 0x20;

/// The helper: `middle` between its pushes and five tests of EDX, which add ESI to EAX.
fn helper(middle: impl Fn(&mut CodeAssembler) -> Result<(), iced_x86::IcedError> + 'static) -> Asm {
    case("", move |a| {
        a.push(esi)?;
        a.push(edi)?;
        middle(a)?;
        for bit in 0..5 {
            let mut skip = a.create_label();
            a.test(edx, 1 << bit)?;
            a.jz(skip)?;
            a.add(eax, esi)?;
            a.set_label(&mut skip)?;
        }
        a.pop(edi)?;
        a.pop(esi)?;
        a.add(eax, edi)?;
        a.ret()
    })
    .1
}

/// What the helper finds on the stack above its caller's return address.
const SLOTS: [u32; 3] = [0x100, 0x2000, 0x3_0000];

/// Runs a loop that calls the helper three times, at an ordinary ESP, with the helper's lowest
/// stack slot at address 0, and with its upper two arguments past 4 GB. `trip` gives EAX as the
/// helper leaves it, from EAX, ESI and EDI as it finds them; `after` looks at the memory, given
/// the number of calls. `copied`: whether the caller's module has a copy of the helper's body.
/// With `profiled`, the caller then calls the helper once more through EAX, and a profile says
/// that this call goes to the helper.
fn check(
    name: &str,
    body: Asm,
    copied: bool,
    profiled: bool,
    trip: fn(u32, u32, u32) -> u32,
    after: fn(&Memory, u32),
) {
    let _serial = crate::tests_exec::serial();
    let mut ctx = Context::new(CPU::default(), 0, 0, Memory::leak_new(1 << 20), &[], &[]);
    let caller = case("", move |a| {
        let mut again = a.create_label();
        a.mov(ecx, 3)?;
        a.set_label(&mut again)?;
        a.add(esi, eax)?;
        a.sub(edi, eax)?;
        a.call(TARGET as u64)?;
        a.add(eax, 1)?;
        a.call(NEXT as u64)?;
        a.sub(ecx, 1)?;
        a.jnz(again)?;
        if profiled {
            a.mov(eax, dword_ptr(POINTER))?;
            a.call(eax)?;
        }
        a.ret()
    });
    let next = case("", |a| {
        a.add(eax, edx)?;
        a.ret()
    });
    let regions = [
        install_leaf(&mut ctx, CODE, caller.1),
        install_leaf(&mut ctx, TARGET, body),
        install_leaf(&mut ctx, NEXT, next.1),
    ];
    let by_pc = regions.iter().map(|r| (r.pc, r)).collect();
    let mut plan = llvm::Indirect::new(&regions, &[], |_| true);
    let mut support = stubs(&BTreeSet::new());
    let mut checked_call = None;
    if profiled {
        // The profile's key is the address of the call instruction (tc's TC_CALL_GUARDS file).
        let through_register = |b: &ir::Block| match b.ops.last() {
            Some(ir::Op::Call(c)) if !matches!(b.ops[c.exit.pc as usize], ir::Op::Const(_)) => {
                Some(c.exit.at)
            }
            _ => None,
        };
        let at = regions[0].blocks.iter().find_map(through_register);
        let hints = [(at.unwrap(), vec![TARGET])].into();
        let helpers = plan.bind_profile(&regions, &hints, |pc| pc == TARGET);
        // tc writes this helper in Rust (tc/src/codegen/tcir.rs): it checks the target and the
        // function cache, and otherwise dispatches as here.
        let helper = &helpers[&vec![TARGET]];
        support += &format!(
            "define i32 @{helper}(ptr %st, i32 %target) {{\n  %r = call i32 @tcir_dispatch(ptr %st, i32 %target)\n  ret i32 %r\n}}\n"
        );
        // Called itself, or handed to the runtime's nested call.
        checked_call = Some([
            format!("= call i32 @{helper}(ptr %st, i32 "),
            format!(", ptr @{helper})"),
        ]);
    }
    let resolve = |pc| Some(format!("tcc_{pc:x}"));
    let emit = |r| llvm::module_tc_linked(r, &by_pc, &resolve, false, &plan).0;
    let (caller, callee) = (emit(&regions[0]), emit(&regions[1]));
    // Or the caller isn't the one this test is about: the copy is refused for the helper's
    // body, not for the loop around its call, when the same loop gets one of another helper
    // (`a_helper_that_is_copied`).
    for text in ["define internal i64 @tcip_", "call i64 @tcip_"] {
        let it = format!("{text}{TARGET:x}(");
        assert_eq!(caller.matches(&it).count(), usize::from(copied), "{caller}");
    }
    if let Some(calls) = checked_call {
        let found: usize = calls.iter().map(|call| caller.matches(call).count()).sum();
        assert_ne!(found, 0, "{caller}");
    }
    // The loader looks for calls of functions that aren't there, and for a name used twice.
    let Some(m) = load_modules(&[&caller, &callee, &support], name, &[CODE]) else {
        return;
    };
    const EDX: u32 = 0b10011;
    // The helper's own ESP is 12 below this one.
    for start in [STACK, 0xc, 0xffff_fff8] {
        let interpreted = check_linked_call(&mut ctx, &m, CODE, DONE, |ctx| {
            let r = &mut ctx.cpu.regs;
            (r.eax, r.edx, r.esp) = (5, EDX, start);
            (r.esi, r.edi) = (0x8000_0007, 0x7fff_fff9);
            (ctx.cpu.fpu.st_top, ctx.cpu.fpu.control) = (8, 0x027f);
            ctx.memory.write::<u32>(start, DONE);
            for (i, x) in SLOTS.into_iter().enumerate() {
                let at = start.wrapping_add(4 * i as u32 + 4);
                ctx.memory.write::<u32>(at, x);
            }
            ctx.memory.write::<f64>(DATA, -0.25);
            ctx.memory.write::<f64>(DATA + 8, 0.375);
            ctx.memory.write::<u32>(POINTER, TARGET);
            for i in 0..6 {
                ctx.memory.write::<f32>(FROM + 4 * i, i as f32 + 1.0);
                ctx.memory.write::<f32>(TO + 4 * i, 0.5);
            }
        });
        // The profiled call's helper here is the dispatcher, which interprets.
        assert_eq!(interpreted, profiled, "ESP {start:#x}");
        let (mut a, mut s, mut d) = (5u32, 0x8000_0007u32, 0x7fff_fff9u32);
        for _ in 0..3 {
            (s, d) = (s.wrapping_add(a), d.wrapping_sub(a));
            a = trip(a, s, d).wrapping_add(1 + EDX);
        }
        if profiled {
            a = trip(TARGET, s, d);
        }
        let r = &ctx.cpu.regs;
        assert_eq!(
            (r.eax, r.esi, r.edi, r.esp),
            (a, s, d, start.wrapping_add(4)),
            "ESP {start:#x}"
        );
        after(&ctx.memory, 3 + u32::from(profiled));
    }
}

/// ESI is added three times: EDX has three of the five bits.
fn added(a: u32, s: u32) -> u32 {
    a.wrapping_add(s.wrapping_mul(3))
}

/// The helper of codex's own test (tests_tcexec_fns.rs tc_loop_fixed_primary): two additions of
/// one double to another, and nothing that could send it to its general body.
fn additions(a: &mut CodeAssembler) -> Result<(), iced_x86::IcedError> {
    let mut inner = a.create_label();
    a.mov(edi, 2)?;
    a.set_label(&mut inner)?;
    a.fld(qword_ptr(DATA))?;
    a.fadd(qword_ptr(DATA + 8))?;
    a.fstp(qword_ptr(DATA))?;
    a.sub(edi, 1)?;
    a.jnz(inner)
}

/// -0.25 after two additions of 0.375 in each call.
fn sum(mem: &Memory, calls: u32) {
    assert_eq!(mem.read::<f64>(DATA), -0.25 + 0.75 * calls as f64);
}

/// This loop's caller does get a copy of a helper that needs no check: what the two helpers below
/// are refused for is their own body.
#[test]
fn a_helper_that_is_copied() {
    check(
        "helper_copied",
        helper(additions),
        true,
        false,
        |a, s, d| added(a, s).wrapping_add(d),
        sum,
    );
}

/// The same caller also calls through a register, and a profile says: to the helper. That call
/// goes through a function that checks the prediction; the loop's call keeps its copy. Both were
/// named `tcip_<helper>`, which opt refuses (issue 2965). The fourth call finds the helper's
/// address in EAX.
#[test]
fn a_profiled_call_of_the_copied_helper() {
    check(
        "helper_copied_and_profiled",
        helper(additions),
        true,
        true,
        |a, s, d| added(a, s).wrapping_add(d),
        sum,
    );
}

/// The two pushes and three arguments share one check of ESP at the top of the helper.
#[test]
fn a_helper_that_checks_its_stack() {
    let body = helper(|a| {
        for slot in [0x10, 0x14, 0x18] {
            a.add(eax, dword_ptr(esp + slot))?;
        }
        additions(a)
    });
    check(
        "helper_checks_stack",
        body,
        false,
        false,
        |a, s, d| {
            let arguments = SLOTS.iter().sum::<u32>();
            added(a.wrapping_add(arguments), s).wrapping_add(d)
        },
        sum,
    );
}

/// The helper's loop over two float arrays checks where they start before its first trip.
#[test]
fn a_helper_with_a_planned_loop() {
    let body = helper(|a| {
        let mut inner = a.create_label();
        a.mov(esi, FROM)?;
        a.mov(edi, TO)?;
        a.mov(ebx, 2)?;
        a.set_label(&mut inner)?;
        for i in [0, 4, 8] {
            a.fld(dword_ptr(esi + i))?;
            a.fadd(dword_ptr(edi + i))?;
            a.fstp(dword_ptr(edi + i))?;
        }
        a.add(esi, 12)?;
        a.add(edi, 12)?;
        a.dec(ebx)?;
        a.jnz(inner)
    });
    check(
        "helper_plans_loop",
        body,
        false,
        false,
        |a, _, d| added(a, FROM + 24).wrapping_add(d),
        |mem, _| {
            // Three times 1 to 6, on top of 0.5.
            let got: [f32; 6] = std::array::from_fn(|i| mem.read(TO + 4 * i as u32));
            assert_eq!(got, [3.5, 6.5, 9.5, 12.5, 15.5, 18.5]);
        },
    );
}
