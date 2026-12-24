//! What the interpreter adds to the executed-instruction counters (ircount.rs, issue 2693).

use crate::ircount::{self, HEAP, STEP};

fn inc_eax(pc: u32) -> iced_x86::Instruction {
    iced_x86::Decoder::with_ip(32, &[0x40], pc as u64, iced_x86::DecoderOptions::NONE).decode()
}

/// A step counts while counting is on and not before: in a module's code (here 0x10000 up,
/// `tests::context`) as a step, elsewhere (code the guest made at run time) apart, since tc has
/// nothing to translate there. An instruction tc IR leaves to a step counts as one. The counters
/// are process-wide and tests run beside this one, so each check is "at least one more".
#[test]
fn steps_and_traps_counted() {
    let _serial = super::tests::serial(); // counting is one switch for the process
    let mut ctx = super::tests::context(&[0x40]);
    let (image, made) = (inc_eax(0x1_0000), inc_eax(0x1000));
    let at = (ircount::get(STEP), ircount::get(HEAP));
    super::step_instr(&mut ctx, &image);
    super::step_instr(&mut ctx, &made);
    assert_eq!((ircount::get(STEP), ircount::get(HEAP)), at, "counting off");
    ircount::set_on(true);
    super::step_instr(&mut ctx, &image);
    let (step, heap) = (ircount::get(STEP) - at.0, ircount::get(HEAP) - at.1);
    super::step_instr(&mut ctx, &made);
    let made = ircount::get(HEAP) - at.1;
    ircount::set_on(false);
    assert!(step >= 1, "{step} steps in the image");
    assert!(made > heap, "{heap} then {made} steps in run-time code");
    // tc IR's step (step.rs) exists only in builds tc IR runs in: not under the DOS features
    // (tools/dos_runtime_tests.sh builds runtime with null_page_check). A listed form it runs
    // is an interpreter step like any other.
    #[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
    {
        let at = ircount::get(STEP);
        ircount::set_on(true);
        // (`step_win`: another test may have installed a DOS program's hooks by now.)
        super::step::step_win(&mut ctx, 0x1_0000);
        ircount::set_on(false);
        assert!(ircount::get(STEP) > at);
        assert_eq!(ctx.cpu.regs.eax, 5);
    }
}

/// `site` lines of the report for `pc`: (exits, instructions).
#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
fn site(pc: u32) -> Option<(u64, u64)> {
    let r = ircount::report();
    let line = r
        .lines()
        .find_map(|l| l.strip_prefix(&format!("site {pc:#x} ")))?;
    let (exits, steps) = line.split_once(' ')?;
    Some((exits.parse().ok()?, steps.parse().ok()?))
}

/// A site whose bytes tc doesn't know (smc_miss.rs): the interpreter runs on from it to the
/// function's return, `run` returns where that went, and the site's exits and instructions are
/// counted while counting is on, under the innermost site; a panic on the way out leaves no
/// site behind.
#[cfg(not(any(feature = "guest-fold", feature = "null_page_check")))]
#[test]
fn rewritten_site_counted() {
    use crate::smc_miss::{self, Why};
    let _serial = super::tests::serial();
    // xor eax, ecx; stc; adc eax, 1; ret
    let mut ctx = super::tests::context(&[0x31, 0xc8, 0xf9, 0x83, 0xd0, 0x01, 0xc3]);
    let mut go = |on: bool| {
        ctx.cpu.regs.eax = 0xffff_fff0;
        ctx.cpu.regs.ecx = 0x0e;
        ctx.cpu.regs.esp = 0x8000;
        ctx.memory.write::<u32>(0x8000, 0x1234);
        ircount::set_on(on);
        let ret = smc_miss::run(&mut ctx, 0x1_0000);
        ircount::set_on(false);
        let r = &ctx.cpu.regs;
        // fffffff0 ^ e = fffffffe; + 1 + CF = 0, carry out, zero.
        assert_eq!((ret, r.eax, r.esp), (0x1234, 0, 0x8004));
        let f = ctx.cpu.flags;
        assert!(f.contains(crate::Flags::CF | crate::Flags::ZF), "{f:?}");
    };
    go(false);
    assert_eq!(site(0x1_0000), None, "counting off");
    go(true);
    go(true);
    assert_eq!(site(0x1_0000), Some((2, 8)));

    let outer = smc_miss::enter(0x2_0000, Why::Rewritten);
    let e = std::panic::catch_unwind(|| {
        let _inner = smc_miss::enter(0x3_0000, Why::Rewritten);
        smc_miss::step();
        std::panic::resume_unwind(Box::new(()));
    });
    assert!(e.is_err());
    smc_miss::step();
    smc_miss::step();
    drop(outer);
    smc_miss::step();
    assert_eq!(
        (site(0x2_0000), site(0x3_0000)),
        (Some((1, 2)), Some((1, 1)))
    );
}
