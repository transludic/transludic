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
