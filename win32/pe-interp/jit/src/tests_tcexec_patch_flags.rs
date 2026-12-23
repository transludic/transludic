//! A shift whose count the program patches defines no flags in tc's flag liveness
//! (front.rs `flags_defined`, `count_patched`): at a count of 0 it keeps the flags it came in
//! with, so a block that ends with its flags still pending (a cmp, not yet written to the
//! state) must hand them over its edge to the shift's block. Were the shift taken to define
//! them, the edge would carry the flags from before the cmp, and the shift at count 0 would
//! keep those (deusex-web issue 2778, mutant "front: a patched shift defines flags"). Run whole
//! against the interpreter (tests_tcexec_fns' harness), which decodes the bytes as they are.

use iced_x86::code_asm::*;
use iced_x86::{Decoder, DecoderOptions};

use crate::tests_exec::Asm;
use crate::tests_tcexec_fns::{CODE, Fun, SPAN, check, fun};

/// After the 5-byte call at CODE: cmp edx, eax (the flags left pending); jmp +0 (so the shl
/// heads a block of its own); shl eax, 1, whose count the callee writes (ebx & 3: 0 in a
/// quarter of the runs); ret.
const SECTION: [&[u8]; 4] = [&[0x39, 0xc2], &[0xeb, 0x00], &[0xc1, 0xe0, 0x01], &[0xc3]];

/// The shl's count byte.
const COUNT_AT: u32 = CODE + 5 + 2 + 2 + 2;

#[test]
fn tc_patched_shift_flags() {
    // Where iced (as tc's smc_offsets) puts the shl's count.
    let ip = COUNT_AT - 2;
    let mut d = Decoder::with_ip(32, SECTION[2], ip as u64, DecoderOptions::NONE);
    let i = d.decode();
    let co = d.get_constant_offsets(&i);
    assert_eq!(
        (co.immediate_offset(), co.immediate_size()),
        (2, 1),
        "{i:?}"
    );
    let body: Asm = Box::new(|a: &mut CodeAssembler| {
        a.call(CODE as u64 + SPAN as u64)?;
        for b in SECTION {
            a.db(b)?;
        }
        Ok(())
    });
    // Its own flags (the and's) differ from the cmp's: those the shl must keep at count 0.
    let patcher: Asm = Box::new(|a: &mut CodeAssembler| {
        a.mov(ecx, ebx)?;
        a.and(ecx, 3)?;
        a.mov(byte_ptr(COUNT_AT), cl)?;
        a.ret()
    });
    let f = Fun {
        writable: true,
        ..fun("cmp; jmp +0; patched shl", body, vec![patcher])
    };
    check("tc_patched_shift_flags", vec![f], 16);
}
