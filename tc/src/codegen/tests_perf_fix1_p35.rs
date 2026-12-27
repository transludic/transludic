//! P35: TC_FLAGS_LIVE=0 must return full sets so IR mode keeps all flags live instead of
//! dropping them.

use super::flaglive::{ALL, CallFlags};
use super::func::{Func, Partition, flag_modes, flags_live_in_calls};
use crate::{Block, BlockType, Instr, Module, WindowsModule};
use std::collections::{BTreeMap, HashMap};

struct ResetFlagsLive;
impl Drop for ResetFlagsLive {
    fn drop(&mut self) {
        super::FLAGS_LIVE_TEST.set(None);
    }
}

fn make_blocks(code: &[(u32, &[u8])]) -> HashMap<u32, Block> {
    let m = Module::Windows(WindowsModule {
        bits: 32,
        ..Default::default()
    });
    code.iter()
        .map(|&(pc, bytes)| {
            let instrs = iced_x86::Decoder::with_ip(32, bytes, pc as u64, 0)
                .into_iter()
                .map(|iced| Instr {
                    ip: m.local_addr(iced.ip32()),
                    iced,
                    hint: None,
                })
                .collect();
            (
                pc,
                Block {
                    name: None,
                    ty: BlockType::Instrs(instrs),
                },
            )
        })
        .collect()
}

#[test]
fn p35_flags_live_disabled_returns_full_sets() {
    const CALLEE: u32 = 0x1000;
    const CALLER: u32 = 0x1020;
    const IND_CALLER: u32 = 0x1040;
    // CALLEE: stc; ret
    // CALLER: call CALLEE; mov eax, 1; ret (normally flags are dead after call, but TC_FLAGS_LIVE=0 keeps them live)
    // IND_CALLER: call eax; ret
    let mut call = vec![0xe8];
    call.extend(CALLEE.wrapping_sub(CALLER + 5).to_le_bytes());
    let blocks = make_blocks(&[
        (CALLEE, &[0xf9, 0xc3]),
        (CALLER, &call),
        (CALLER + 5, &[0xb8, 1, 0, 0, 0, 0xc3]),
        (IND_CALLER, &[0xff, 0xd0]),
        (IND_CALLER + 2, &[0xc3]),
    ]);
    let part = Partition {
        jump_targets: HashMap::new(),
        incomplete_jumps: Default::default(),
        emitted_blocks: blocks.len(),
        funcs: vec![
            Func {
                entry: CALLEE,
                blocks: [CALLEE].into(),
            },
            Func {
                entry: CALLER,
                blocks: [CALLER, CALLER + 5].into(),
            },
            Func {
                entry: IND_CALLER,
                blocks: [IND_CALLER, IND_CALLER + 2].into(),
            },
        ],
        owner: BTreeMap::from([
            (CALLEE, CALLEE),
            (CALLER, CALLER),
            (CALLER + 5, CALLER),
            (IND_CALLER, IND_CALLER),
            (IND_CALLER + 2, IND_CALLER),
        ]),
        split: HashMap::new(),
    };
    let _reset = ResetFlagsLive;
    super::FLAGS_LIVE_TEST.set(Some(false));

    let mode = CallFlags::Readers {
        entry: Default::default(),
        ret: Default::default(),
    };
    let (live, consumed, ind) = flags_live_in_calls(&part.funcs[1], &part, &blocks, &mode);
    assert_eq!(live.get(&CALLER), Some(&ALL));
    assert_eq!(live.get(&(CALLER + 5)), Some(&ALL));
    assert!(consumed.contains(&CALLEE), "{consumed:x?}");
    assert!(!ind);

    let (ind_live, _, ind_flag) = flags_live_in_calls(&part.funcs[2], &part, &blocks, &mode);
    assert_eq!(ind_live.get(&IND_CALLER), Some(&ALL));
    assert!(ind_flag);

    let CallFlags::Readers { entry, ret } = flag_modes(&part, &blocks, &Default::default()) else {
        unreachable!()
    };
    assert!(entry.contains(&CALLEE) && entry.contains(&CALLER) && entry.contains(&IND_CALLER));
    assert!(
        ret.contains(&CALLEE),
        "flag_modes must keep CALLEE in ret when TC_FLAGS_LIVE=0: {ret:x?}"
    );
}
