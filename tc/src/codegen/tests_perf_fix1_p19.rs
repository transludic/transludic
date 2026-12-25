//! P19: flat DOS SMC handling must match Windows for n == 0 (branch retargets) and interpret
//! unsupported versions instead of refusing the function.

use super::CodeGen;
use super::func::{Func, Partition};
use crate::{Module, SmcSite, State, WindowsModule};
use std::collections::{BTreeMap, BTreeSet, HashMap};

fn lower_dos_smc(
    code: &[(u32, &[u8])],
    sites: Vec<SmcSite>,
) -> Result<crate::ir::Region, (&'static str, Option<(u32, iced_x86::Mnemonic)>)> {
    let mut state = State {
        module: Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: true,
            ..Default::default()
        }),
        smc_sites: sites,
        ..Default::default()
    };
    state.mem.reserve("code".into(), 0x1000, 0x1000);
    for &(pc, bytes) in code {
        state.mem.write_bytes(pc, bytes);
    }
    let blocks = super::tests::blocks32(code);
    let pcs: BTreeSet<u32> = code.iter().map(|c| c.0).collect();
    let owner: BTreeMap<u32, u32> = pcs.iter().map(|&pc| (pc, 0x1000)).collect();
    let part = Partition {
        jump_targets: HashMap::new(),
        emitted_blocks: pcs.len(),
        funcs: vec![Func {
            entry: 0x1000,
            blocks: pcs,
        }],
        owner,
        split: HashMap::new(),
    };
    CodeGen::new(&state, false, false, false).try_ir(&part.funcs[0], &part, &blocks)
}

#[test]
fn p19_flat_dos_smc_branch_retarget_lowers() {
    // 0x1000: jmp 0x1004 (eb 02), rewritten to jmp 0x1002 (eb 00); 0x1002: nop; nop; 0x1004: ret.
    let code: &[(u32, &[u8])] = &[
        (0x1000, &[0xeb, 0x02]),
        (0x1002, &[0x90, 0x90]),
        (0x1004, &[0xc3]),
    ];
    let site = SmcSite {
        start: 0x1000,
        end: 0x1002,
        variants: vec![vec![0xeb, 0x02], vec![0xeb, 0x00]],
    };
    let res = lower_dos_smc(code, vec![site]);
    assert!(
        res.is_ok(),
        "flat DOS SMC jump retarget must lower: {res:?}"
    );
}

#[test]
fn p19_flat_dos_smc_unsupported_variant_is_interpreted_not_refused() {
    // 0x1000: nop; ret, with SMC variant 0xce (into, a trap unsupported in flat DOS IR).
    let code: &[(u32, &[u8])] = &[(0x1000, &[0x90, 0xc3])];
    let site = SmcSite {
        start: 0x1000,
        end: 0x1001,
        variants: vec![vec![0x90], vec![0xce]],
    };
    let res = lower_dos_smc(code, vec![site]);
    assert!(
        res.is_ok(),
        "flat DOS SMC unsupported variant must be interpreted, not refuse build: {res:?}"
    );
}
