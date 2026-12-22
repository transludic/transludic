//! `wasm::store_groups` (issue 2590 (c)): which stores share one code-page map check, and where
//! it is made. Expected values follow from the rule itself (wasm.rs `StoreGroups`): a group is
//! two or more stores with one root value in one segment, spanning fewer than GROUP_SPAN bytes
//! from the first byte of the lowest to the last byte of the highest, checked before its first
//! store. tests_codewrite runs grouped stores into compiled code end to end.

use crate::ir::*;
use crate::wasm::{GROUP_SPAN, StoreGroups, store_groups};

const ESP: u32 = 6;

/// `[Param(esp), Const(v), ...]`, then a store per (offset, size) at esp + offset.
fn stores_at(offs: &[(i32, u8)]) -> Vec<Op> {
    let mut ops = vec![Op::Param(ESP), Op::Const(7)];
    for &(off, size) in offs {
        let k = ops.len() as V;
        ops.push(Op::Const(off as u32));
        ops.push(Op::Bin(Bin::Add, 0, k));
        ops.push(Op::Store {
            size,
            addr: k + 1,
            val: 1,
        });
    }
    ops
}

fn grouped(g: &StoreGroups) -> Vec<usize> {
    (0..g.grouped.len()).filter(|&i| g.grouped[i]).collect()
}

/// Two pushes (esp - 4, then that - 4): one group on esp, its check right after esp's
/// definition (op 0), before the first store; lo the lower push's first byte, hi the upper
/// push's last.
#[test]
fn storegroups_pushes_share_a_check_before_the_first_store() {
    let ops = vec![
        Op::Param(ESP),
        Op::Const(7),
        Op::Const(4),
        Op::Bin(Bin::Sub, 0, 2),
        Op::Store {
            size: 4,
            addr: 3,
            val: 1,
        },
        Op::Bin(Bin::Sub, 3, 2),
        Op::Store {
            size: 4,
            addr: 5,
            val: 1,
        },
    ];
    let g = store_groups(&ops);
    assert_eq!(g.checks, vec![(1, Some(0), -8, -1)]);
    assert_eq!(grouped(&g), vec![4, 6]);
}

/// The span counts the last store's width: bytes 0..=4095 (a dword at 4092) fit in a group, a
/// dword at 4093 (its last byte is 4096: three pages from a page-aligned root's) does not.
#[test]
fn storegroups_span_counts_the_store_width() {
    assert_eq!(GROUP_SPAN, 4096);
    let g = store_groups(&stores_at(&[(0, 4), (4092, 4)]));
    assert_eq!(g.checks, vec![(1, Some(0), 0, 4095)]);
    let g = store_groups(&stores_at(&[(0, 4), (4093, 4)]));
    assert_eq!(g.checks, vec![], "{g:?}");
    assert!(grouped(&g).is_empty());
    // Bytes, below the root.
    let g = store_groups(&stores_at(&[(-4096, 1), (-1, 1)]));
    assert_eq!(g.checks, vec![(1, Some(0), -4096, -1)]);
}

/// A store too far from its root's group stays on its own check; a later one in reach still
/// joins the group (whose range then is the pages it checks).
#[test]
fn storegroups_far_store_keeps_its_own_check() {
    let ops = stores_at(&[(-0x2004, 4), (-0x20, 4), (-0x10ff, 4)]);
    let g = store_groups(&ops);
    assert_eq!(g.checks, vec![(1, Some(0), -0x2004, -0x10fc)]);
    // The stores are ops 4, 7 and 10.
    assert_eq!(grouped(&g), vec![4, 10]);
}

/// A lone store keeps its own check (a group's costs as much).
#[test]
fn storegroups_one_store_no_group() {
    let g = store_groups(&stores_at(&[(-4, 4)]));
    assert_eq!(
        g,
        StoreGroups {
            grouped: vec![false; 5],
            checks: vec![],
        }
    );
}

/// A host call (`Ext`, `Fallback`) cuts the block: the stores after it form their own group,
/// checked after the call returns (it may have published a region into the pages they write).
#[test]
fn storegroups_cut_at_host_calls() {
    for host in [
        Op::Ext {
            target: 1,
            state: [0; NP],
        },
        Op::Fallback {
            k: 0,
            count: 0,
            frame: 0,
            state: [0; NP],
        },
    ] {
        let mut ops = stores_at(&[(-4, 4), (-8, 4)]);
        let h = ops.len();
        ops.push(host);
        let k = ops.len() as V;
        for off in [-12i32, -16] {
            let c = ops.len() as V;
            ops.push(Op::Const(off as u32));
            ops.push(Op::Bin(Bin::Add, 0, c));
            ops.push(Op::Store {
                size: 4,
                addr: c + 1,
                val: 1,
            });
        }
        let g = store_groups(&ops);
        assert_eq!(
            g.checks,
            vec![(1, Some(0), -8, -1), (h + 1, Some(0), -16, -9)],
            "{:?}",
            ops[h]
        );
        assert_eq!(grouped(&g), vec![4, 7, k as usize + 2, k as usize + 5]);
    }
}

/// Constant addresses group as one root (None); roots are told apart, and a root defined in
/// the block (here a state load, as after a fallback) is checked after its definition.
#[test]
fn storegroups_roots() {
    let ops = vec![
        Op::Param(ESP),    // 0
        Op::Const(7),      // 1
        Op::Const(0x2101), // 2
        Op::Store {
            size: 1,
            addr: 2,
            val: 1,
        }, // 3
        Op::Const(0x2104), // 4
        Op::Store {
            size: 1,
            addr: 4,
            val: 1,
        }, // 5
        Op::LoadState(0),  // 6: another root
        Op::Const(8),      // 7
        Op::Bin(Bin::Add, 7, 6), // 8: 8 + root 6
        Op::Store {
            size: 2,
            addr: 8,
            val: 1,
        }, // 9
        Op::Store {
            size: 4,
            addr: 6,
            val: 1,
        }, // 10
        Op::Store {
            size: 4,
            addr: 0,
            val: 1,
        }, // 11: esp's only store
    ];
    let g = store_groups(&ops);
    assert_eq!(
        g.checks,
        vec![(0, None, 0x2101, 0x2104), (7, Some(6), 0, 9)]
    );
    assert_eq!(grouped(&g), vec![3, 5, 9, 10]);
}

/// Offsets wrap as guest addresses do: esp - 8 and esp + 4 are one group from -8 to 7.
#[test]
fn storegroups_negative_and_positive_offsets() {
    let g = store_groups(&stores_at(&[(-8, 4), (4, 4)]));
    assert_eq!(g.checks, vec![(1, Some(0), -8, 7)]);
}

/// Two roots live across a host call share the segment's start (`at`) but never a group: each
/// root's stores get their own range. One check over both (the first root with every offset)
/// would read pages near esp for stores made through ebx.
#[test]
fn storegroups_roots_apart_in_one_segment() {
    let mut ops = vec![
        Op::Param(ESP), // 0
        Op::Param(3),   // 1: ebx
        Op::Const(7),   // 2
        Op::Ext {
            target: 1,
            state: [0; NP],
        }, // 3
    ];
    for (root, off) in [(0, -4i32), (1, 0x5000), (0, -8), (1, 0x5004)] {
        let c = ops.len() as V;
        ops.push(Op::Const(off as u32));
        ops.push(Op::Bin(Bin::Add, root, c));
        ops.push(Op::Store {
            size: 4,
            addr: c + 1,
            val: 2,
        });
    }
    let g = store_groups(&ops);
    assert_eq!(
        g.checks,
        vec![(4, Some(0), -8, -1), (4, Some(1), 0x5000, 0x5007)]
    );
    assert_eq!(grouped(&g), vec![6, 9, 12, 15]);
}
