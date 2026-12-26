//! tc IR's pushfw and popfw (66 9c, 66 9d). Intel SDM vol. 2B: PUSHF with a 16-bit operand
//! pushes the low 16 bits of EFLAGS, esp less 2; POPF with one pops a word into them, esp more
//! 2, and leaves the upper 16 bits. At CPL 3 it writes CF PF AF ZF SF TF DF OF NT and leaves IF
//! and IOPL.
//! The model's flags word holds CF PF ZF SF OF, DF and whatever a popf last left in the other
//! bits: arithmetic leaves AF alone, and bit 1 and IF, which the processor pushes as ones, are
//! not set in it (as pushfd has it; tests_tcexec_ops2 tc_ops2_flags_image). So the bodies mask
//! each pushed image down to the bits both have before anything reads it. The expected values of
//! the executed cases are this processor's (tests_hostrun), but for the case with pushfd and
//! popfd, which 64-bit code doesn't have: those are from the manual.

use std::cell::RefCell;
use std::collections::HashMap;

use iced_x86::code_asm::*;
use iced_x86::{Code, Instruction};

use crate::tests_ir::tc_blocks;
use crate::tests_tcexec_fns::{DATA, DONE, Hooks, Out, b, check_both, fun, out};
use crate::{front, ir, llvm};

/// `<bytes>` lowered whole for tc: its first instruction, the sizes of its loads and stores in
/// order (stores negative), and its exits' kinds.
pub(crate) fn lowered(bytes: &[u8]) -> (Instruction, Vec<i8>, Vec<u32>) {
    let blocks = tc_blocks(&[(0x1000, bytes)]);
    let f = front::tcfn::form(0x1000, &[(0x1000, &blocks[0].1[..])]).expect("formed");
    let (r, st) = front::tcfn::lower(&f);
    assert_eq!(st.fallbacks, 0, "{bytes:x?}");
    ir::verify(&r).unwrap();
    llvm::tc_check(&r).unwrap();
    let (mut accesses, mut exits) = (Vec::new(), Vec::new());
    for op in r.blocks.iter().flat_map(|b| &b.ops) {
        match op {
            ir::Op::Load { size, .. } => accesses.push(*size as i8),
            ir::Op::Store { size, .. } => accesses.push(-(*size as i8)),
            ir::Op::Br(ir::Target::Out(x)) | ir::Op::BrIf(_, ir::Target::Out(x)) => {
                exits.push(x.kind)
            }
            _ => {}
        }
    }
    (blocks[0].1[0], accesses, exits)
}

/// The two encodings, two bytes each, taken for tc only. pushfw is one word stored and popfw one
/// word loaded, beside the ret's own load and exit; pushfd and popfd are a dword, as before.
#[test]
fn tc_pushfw_forms() {
    let (_, ret, out) = lowered(&[0xc3]);
    assert_eq!(ret, [4]);
    for (bytes, code, step, access) in [
        (&[0x66, 0x9c, 0xc3][..], Code::Pushfw, -2, -2),
        (&[0x66, 0x9d, 0xc3], Code::Popfw, 2, 2),
        (&[0x9c, 0xc3], Code::Pushfd, -4, -4),
        (&[0x9d, 0xc3], Code::Popfd, 4, 4),
    ] {
        let (i, accesses, exits) = lowered(bytes);
        assert_eq!(
            (i.code(), i.len(), i.stack_pointer_increment()),
            (code, bytes.len() - 1, step)
        );
        assert!(
            front::supported(&i) && !front::jit_supported(&i),
            "{code:?}"
        );
        // The ret after a push loads what was pushed: two of the bytes, or all four forwarded.
        assert_eq!(accesses[0], access, "{code:?}");
        assert!(accesses[1..] == ret[..] || code == Code::Pushfd, "{code:?}");
        assert_eq!(exits, out, "{code:?}");
    }
}

/// eax = 0x11223344, ecx = 0x55667788, edx = 0x99aabbcc, ebx = 0xddeeff00 (b8+rd id).
macro_rules! with_regs {
    ($($b:expr),* $(,)?) => {
        &[
            0xb8, 0x44, 0x33, 0x22, 0x11, 0xb9, 0x88, 0x77, 0x66, 0x55, 0xba, 0xcc, 0xbb, 0xaa,
            0x99, 0xbb, 0x00, 0xff, 0xee, 0xdd, $($b),*
        ]
    };
}

/// The bodies: 32-bit code that means the same in 64-bit code and uses memory only through esp.
/// `and word [esp], m` (66 81 24 24 iw) is the mask of a pushed image: 0x0cc5 is CF PF ZF SF DF
/// OF, 0x0cd5 those and AF, where the last thing to write the flags was a popfw.
const BODIES: &[(&str, &[u8])] = &[
    // pushfw; mask 0x0cd5; pop ax: the flags the function is entered with, none.
    (
        "at entry",
        &[0x66, 0x9c, 0x66, 0x81, 0x24, 0x24, 0xd5, 0x0c, 0x66, 0x58],
    ),
    // cmp eax, ecx; pushfw; mask; pop dx. add eax, 0xeeddccbc (to 0, with a carry); pushfw;
    // mask; pop bx. std; pushfw; mask; cld; pop cx.
    (
        "after arithmetic",
        with_regs![
            0x39, 0xc8, 0x66, 0x9c, 0x66, 0x81, 0x24, 0x24, 0xc5, 0x0c, 0x66, 0x5a, 0x05, 0xbc,
            0xcc, 0xdd, 0xee, 0x66, 0x9c, 0x66, 0x81, 0x24, 0x24, 0xc5, 0x0c, 0x66, 0x5b, 0xfd,
            0x66, 0x9c, 0x66, 0x81, 0x24, 0x24, 0xc5, 0x0c, 0xfc, 0x66, 0x59,
        ],
    ),
    // push 0x0cd5; popfw; setb al; sete ah; sets cl; seto ch; setp dh; pushfw; mask; pop bx.
    // push 1; popfw; adc edx, 0. push 0; popfw; pushfw; mask; pop bp. push 0x0885; popfw: the
    // flags at the end.
    (
        "popfw",
        with_regs![
            0x66, 0x68, 0xd5, 0x0c, 0x66, 0x9d, 0x0f, 0x92, 0xc0, 0x0f, 0x94, 0xc4, 0x0f, 0x98,
            0xc1, 0x0f, 0x90, 0xc5, 0x0f, 0x9a, 0xc6, 0x66, 0x9c, 0x66, 0x81, 0x24, 0x24, 0xd5,
            0x0c, 0x66, 0x5b, 0x66, 0x68, 0x01, 0x00, 0x66, 0x9d, 0x83, 0xd2, 0x00, 0x66, 0x68,
            0x00, 0x00, 0x66, 0x9d, 0x66, 0x9c, 0x66, 0x81, 0x24, 0x24, 0xd5, 0x0c, 0x66, 0x5d,
            0x66, 0x68, 0x85, 0x08, 0x66, 0x9d,
        ],
    ),
    // mov ecx, 5; again: push cx; popfw; adc ebx, 0; dec ecx (ff c9); jnz again: CF is bit 0 of
    // the counter, so ebx goes up at 5, 3 and 1.
    (
        "a loop of popfw",
        &[
            0xb9, 0x05, 0x00, 0x00, 0x00, 0x66, 0x51, 0x66, 0x9d, 0x83, 0xd3, 0x00, 0xff, 0xc9,
            0x75, 0xf5,
        ],
    ),
];

/// The bodies decode alike as 32-bit and as 64-bit code.
#[test]
fn the_bodies_read_alike_in_both_modes() {
    crate::tests_tcfn_push16::read_alike(BODIES);
}

/// Executed, compiled and in the interpreter, against this processor (tests_hostrun
/// check_bodies): the registers, CF PF ZF SF OF, the stack pointer each body leaves and the
/// stack's bytes, the untouched ones beside each word included.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn tc_pushfw_runs() {
    crate::tests_hostrun::check_bodies("tc_pushfw_runs", BODIES, 6, 0x8c5);
}

/// What the processor leaves, spelled out for one starting state, by the manual.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn the_processor_does_what_the_manual_says() {
    use crate::tests_hostrun::expected;
    use crate::tests_tcexec_fns::{DATA_LEN, STACK, STACK_LO};
    let mut mem = vec![0u8; DATA_LEN as usize];
    mem.extend(std::iter::repeat_n(0x5a, (STACK - STACK_LO) as usize));
    mem.extend(DONE.to_le_bytes());
    // eax, ecx, edx, ebx, esi, edi, esp, ebp.
    let start = ([1, 2, 3, 4, 5, 6, STACK, 0x0bad_f00d], mem);
    let run = |name: &str| {
        let body = BODIES.iter().find(|(n, _)| *n == name).unwrap().1;
        let (regs, flags, mem) = expected(body, &start);
        let stack = &mem[DATA_LEN as usize..];
        let esp_after = u32::from_le_bytes(mem[0x1f0..0x1f4].try_into().unwrap());
        // The words nearest the return address, the last first: 0x1fc.. is [esp - 4] and up.
        let words = [stack[0x1fc..0x1fe].to_vec(), stack[0x1fe..0x200].to_vec()];
        assert_eq!(
            (esp_after, &words[0][..]),
            (STACK, &[0x5a, 0x5a][..]),
            "{name}"
        );
        (
            regs,
            flags & 0x8c5,
            u16::from_le_bytes([words[1][0], words[1][1]]),
        )
    };
    // The mask's result 0 sets ZF and PF (0x44).
    let (regs, flags, word) = run("at entry");
    assert_eq!((regs[0], flags, word), (0, 0x44, 0));
    // 0x11223344 - 0x55667788 = 0xbbbbbbbc: CF, SF. 0x11223344 + 0xeeddccbc = 2^32: CF, ZF, PF.
    // The mask's 0x0045 sets none; std: DF. The last mask's 0x0400 has a low byte of 0: PF.
    let (regs, flags, word) = run("after arithmetic");
    assert_eq!(
        regs[..4],
        [0, 0x5566_0400, 0x99aa_0081, 0xddee_0045],
        "{regs:x?}"
    );
    assert_eq!((flags, word), (4, 0x0400));
    // Every condition holds after 0x0cd5; edx is 0x99aa01cc and one carry.
    let (regs, flags, word) = run("popfw");
    assert_eq!(
        regs[..4],
        [0x1122_0101, 0x5566_0101, 0x99aa_01cd, 0xddee_0cd5],
        "{regs:x?}"
    );
    assert_eq!((regs[7], flags, word), (0x0bad_0000, 0x885, 0x0885));
    // The last adc carries nothing out, and dec's 0 sets ZF and PF.
    let (regs, flags, word) = run("a loop of popfw");
    assert_eq!((regs[1], regs[3], flags, word), (0, 7, 0x44, 1));
}

/// popfw leaves the upper half of EFLAGS: the ID flag (bit 21), which popfd sets or clears first,
/// is in the image pushfd pushes afterwards, the low half is the popped word, whatever a cmp in
/// between computed, and pushfw pushes that low half.
#[test]
fn tc_popfw_keeps_the_upper_half() {
    // CF PF AF ZF SF DF OF: what the manual has popfw write of the bits the model keeps.
    const LOW: u32 = 0xcd5;
    const ID: u32 = 0x20_0000;
    // A dword to popfd and a word to popfw (bit 1 set to match interpreter's pushed_image).
    const IN: [(u32, u16); 6] = [
        (ID | 2, 2),
        (ID | LOW | 2, 3),
        (2, 0xcd7),
        (LOW | 2, 0x0c2),
        (ID | 0x46, 0x893),
        (0x803, 0x416),
    ];
    let body = b(|a| {
        a.push(dword_ptr(esi))?;
        a.popfd()?;
        a.cmp(eax, ecx)?;
        // push word [esi+4]; popfw
        a.db(&[0x66, 0xff, 0x76, 0x04, 0x66, 0x9d])?;
        a.pushfd()?;
        a.pop(eax)?;
        // pushfw; pop dx
        a.db(&[0x66, 0x9c, 0x66, 0x5a])?;
        a.cld()?;
        a.ret()
    });
    let pre: RefCell<HashMap<usize, [u32; 8]>> = RefCell::new(HashMap::new());
    let prep = |k: usize, ctx: &mut runtime::Context| {
        let (d, w) = IN[k % IN.len()];
        ctx.memory.write::<u32>(DATA, d);
        ctx.memory.write::<u16>(DATA + 4, w);
        pre.borrow_mut().insert(k, out(ctx, 0).regs);
    };
    let oracle = |_: &str, k: usize, c: &Out, i: &Out| {
        let (d, w) = IN[k % IN.len()];
        let mut regs = pre.borrow()[&k];
        // eax and dx: the bits the manual gives, the others not compared.
        regs[0] = d & ID | w as u32 & LOW;
        regs[2] = regs[2] & 0xffff_0000 | w as u32 & LOW;
        regs[6] += 4;
        let mut bad = Vec::new();
        for (who, o) in [("compiled", c), ("interp", i)] {
            let mut got = o.regs;
            got[0] &= ID | LOW;
            got[2] &= 0xffff_0000 | LOW;
            if got != regs {
                bad.push(format!("{who}: regs {got:x?}, not {regs:x?}"));
            }
            if o.ret != DONE {
                bad.push(format!("{who}: returned to {:#x}", o.ret));
            }
        }
        bad
    };
    check_both(
        "tc_popfw_keeps_the_upper_half",
        &[fun("popfd, cmp, popfw, pushfd, pushfw", body, Vec::new())],
        2 * IN.len(),
        &Hooks {
            prep: &prep,
            oracle: &oracle,
        },
    );
}
