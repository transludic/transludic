//! Fixes from the tc/dos retro review (issues 880-882 and later): flag liveness across flat-DOS
//! calls and shared `instrs32` test helper.

use super::flaglive::{CallFlags, live_in_calls};
use super::func::{Func, Partition, flag_modes};
use super::tests::blocks32;
use iced_x86::RflagsBits;
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn partition(funcs: &[(u32, &[u32])]) -> Partition {
    Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        funcs: funcs
            .iter()
            .map(|&(entry, b)| Func {
                entry,
                blocks: b.iter().copied().collect::<BTreeSet<_>>(),
            })
            .collect(),
        owner: funcs
            .iter()
            .flat_map(|&(entry, b)| b.iter().map(move |&x| (x, entry)))
            .collect::<BTreeMap<_, _>>(),
        emitted_blocks: funcs.iter().map(|f| f.1.len()).sum(),
        split: HashMap::new(),
    }
}

fn cf_live(live: &HashMap<u32, u32>, addr: u32) -> bool {
    live.get(&addr).copied().unwrap_or(0) & RflagsBits::CF != 0
}

#[test]
fn flat_dos_ret_hands_flags_back() {
    // Issue 880. A Watcom-style helper at 0x2000 sets CF and jumps to a shared epilogue
    // (`clc; jmp done` / `done: pop ebx; ret`); its caller at 0x1000 reads CF after the call
    // (`call 0x2000; jc 0x1010`). The ret hands the flags to the caller, so CF stays live on
    // the jump into `done`.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x72, 0x09]),
        (0x1007, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf8, 0xeb, 0x0d]),
        (0x2010, &[0x5b, 0xc3]),
        // A helper nobody reads flags from: its ret keeps nothing live.
        (0x3000, &[0xf8, 0xeb, 0x0d]),
        (0x3010, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000, 0x2010]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    let mode = flag_modes(&part, &blocks, &Default::default());
    let live = |f: usize| {
        let cfg = super::dataflow::Cfg::new(&part.funcs[f], &blocks, &part.jump_targets);
        live_in_calls(&cfg, &mode).0
    };
    let helper = live(1);
    assert!(cf_live(&helper, 0x2010), "{helper:x?}");
    assert!(!cf_live(&live(2), 0x3010));
    // Compiled code's ABI: a ret reads nothing.
    let cfg = super::dataflow::Cfg::new(&part.funcs[1], &blocks, &part.jump_targets);
    let abi = live_in_calls(&cfg, &CallFlags::Abi).0;
    assert!(!cf_live(&abi, 0x2010));
}

/// The 32-bit instructions in `bytes`, decoded at 0x1000, as a Windows module's.
pub(super) fn instrs32(bytes: &[u8]) -> (crate::State, Vec<crate::Instr>) {
    let state = crate::State {
        module: crate::Module::Windows(crate::WindowsModule {
            bits: 32,
            ..Default::default()
        }),
        ..Default::default()
    };
    let instrs = iced_x86::Decoder::with_ip(32, bytes, 0x1000, iced_x86::DecoderOptions::NONE)
        .into_iter()
        .map(|iced| crate::Instr {
            ip: state.module.local_addr(iced.ip32()),
            iced,
            hint: None,
        })
        .collect();
    (state, instrs)
}

#[test]
fn flat_dos_ret_after_tail_jump() {
    // Issue 880, through a tail jump: the caller reads CF after `call 0x2000`; 0x2000 is
    // `stc; jmp 0x4000`, another function, whose `pop ebx; ret` hands the flags back. So
    // 0x4000's ret reads them, and CF is live at its entry.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x72, 0x09]),
        (0x1007, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf9, 0xe9, 0xfa, 0x1f, 0x00, 0x00]),
        (0x4000, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000]),
        (0x4000, &[0x4000]),
    ]);
    let mode = flag_modes(&part, &blocks, &Default::default());
    let cfg = super::dataflow::Cfg::new(&part.funcs[2], &blocks, &part.jump_targets);
    let live = live_in_calls(&cfg, &mode).0;
    assert!(cf_live(&live, 0x4000), "{live:x?}");
}

#[test]
fn flat_dos_ret_after_indirect_call() {
    // Issue 880 through a pointer: the caller reads CF after `call [eax]`; the function at
    // 0x2000 (`clc; jmp done / done: pop ebx; ret`) has its address taken, so its ret hands
    // the flags back. A function whose address isn't taken (0x3000) stays as it was.
    let blocks = blocks32(&[
        (0x1000, &[0xff, 0x10]),
        (0x1002, &[0x72, 0x0c]),
        (0x1004, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf8, 0xeb, 0x0d]),
        (0x2010, &[0x5b, 0xc3]),
        (0x3000, &[0xf8, 0xeb, 0x0d]),
        (0x3010, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1002, 0x1004, 0x1010]),
        (0x2000, &[0x2000, 0x2010]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    let mode = flag_modes(&part, &blocks, &[0x2000].into_iter().collect());
    let live = |f: usize| {
        let cfg = super::dataflow::Cfg::new(&part.funcs[f], &blocks, &part.jump_targets);
        live_in_calls(&cfg, &mode).0
    };
    assert!(cf_live(&live(1), 0x2010));
    assert!(!cf_live(&live(2), 0x3010));
}

#[test]
fn flat_dos_ret_after_unknown_jump_and_taken_block() {
    // Issue 880 (review): a returning function that leaves by a jump with no known target
    // (`stc; jmp eax`) hands back the flags of any function whose address is taken; and an
    // address taken inside a function (0x3010, a block of 0x3000) counts as its function.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]),
        (0x1005, &[0x72, 0x09]),
        (0x1007, &[0x31, 0xc0, 0xc3]),
        (0x1010, &[0xc3]),
        (0x2000, &[0xf9, 0xff, 0xe0]),
        (0x3000, &[0xf8, 0xeb, 0x0d]),
        (0x3010, &[0x5b, 0xc3]),
    ]);
    let part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    let mode = flag_modes(&part, &blocks, &[0x3010].into_iter().collect());
    let cfg = super::dataflow::Cfg::new(&part.funcs[2], &blocks, &part.jump_targets);
    let live = live_in_calls(&cfg, &mode).0;
    assert!(cf_live(&live, 0x3010), "{live:x?}");
}

#[test]
fn h259_incomplete_jump_table_keeps_returned_flags_live() {
    // H259: caller (0x1000) calls F (0x2000) and tests CF (`jc`). F has an incomplete jump
    // table (`jmp [eax*4 + 0x4000]` at 0x2000, known target 0x2010 inside F) whose trimmed case
    // can reach H (0x3000 -> 0x3010, returning carry). `flag_modes` must use `Cfg::for_part` so
    // `ends_unknown` sees `incomplete_jumps` and keeps CF live at H's return (0x3010), whereas a
    // complete jump table with the same known targets leaves H's CF dead.
    let blocks = blocks32(&[
        (0x1000, &[0xe8, 0xfb, 0x0f, 0x00, 0x00]), // call 0x2000
        (0x1005, &[0x72, 0x09]),                   // jc 0x1010
        (0x1007, &[0x31, 0xc0, 0xc3]),             // xor eax, eax; ret
        (0x1010, &[0xc3]),                         // ret
        (0x2000, &[0xff, 0x24, 0x85, 0x00, 0x40, 0x00, 0x00]), // jmp [eax*4 + 0x4000]
        (0x2010, &[0x5b, 0xc3]),                   // pop ebx; ret
        (0x3000, &[0xf9, 0xeb, 0x0d]),             // stc; jmp 0x3010
        (0x3010, &[0x5b, 0xc3]),                   // pop ebx; ret
    ]);
    let mut part = partition(&[
        (0x1000, &[0x1000, 0x1005, 0x1007, 0x1010]),
        (0x2000, &[0x2000, 0x2010]),
        (0x3000, &[0x3000, 0x3010]),
    ]);
    part.jump_targets.insert(0x2000, vec![0x2010]);
    let taken: std::collections::HashSet<u32> = [0x3000].into_iter().collect();

    // Negative control: complete jump table (not in `incomplete_jumps`) does not mark H.
    let complete_mode = flag_modes(&part, &blocks, &taken);
    let h_cfg_complete = super::dataflow::Cfg::for_part(&part.funcs[2], &blocks, &part);
    let h_live_complete = live_in_calls(&h_cfg_complete, &complete_mode).0;
    assert!(
        !cf_live(&h_live_complete, 0x3010),
        "complete jump table must not mark unrelated H: {h_live_complete:x?}"
    );

    // Incomplete jump table: trimmed case may reach H, so H must preserve CF at its return.
    part.incomplete_jumps.insert(0x2000);
    let incomplete_mode = flag_modes(&part, &blocks, &taken);
    let h_cfg = super::dataflow::Cfg::for_part(&part.funcs[2], &blocks, &part);
    let h_live = live_in_calls(&h_cfg, &incomplete_mode).0;
    assert!(
        cf_live(&h_live, 0x3010),
        "H259: incomplete jump table in F must keep CF live at H's return: {h_live:x?}"
    );
    let f_cfg = super::dataflow::Cfg::for_part(&part.funcs[1], &blocks, &part);
    let f_live = live_in_calls(&f_cfg, &incomplete_mode).0;
    assert!(
        cf_live(&f_live, 0x2010),
        "H259: F's own return must keep CF live too: {f_live:x?}"
    );
}
