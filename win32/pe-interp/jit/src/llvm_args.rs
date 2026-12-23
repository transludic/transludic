//! Stack argument forwarding for a direct call into a primary entry.
//! These are serial-only proofs. The emitter must retain the guest stores,
//! guard the specialized call with tcir_parallel == 0 and leave ordinary
//! loads in the parallel and resume entries.
use super::*;

const ESP: usize = 6;
const WORDS: usize = 8;
const MAX_ARGS: u32 = 4;

fn stack(ops: &[Op], addr: V) -> Option<u32> {
    let (base, offset) = ranges::displacement(ops, addr)?;
    (base == ESP as u32).then_some(offset as u32)
}

// Displacements are relative to the same block parameter, modulo 2^32.
// Either first byte can fall inside the other access, including across zero.
fn overlaps(slot: u32, addr: u32, size: u8) -> bool {
    addr.wrapping_sub(slot) < 4 || slot.wrapping_sub(addr) < size as u32
}

fn harmless(op: &Op) -> bool {
    matches!(
        op,
        Op::Param(_)
            | Op::Const(_)
            | Op::Bin(..)
            | Op::Eqz(_)
            | Op::Popcnt(_)
            | Op::Select(..)
            | Op::Load { .. }
            | Op::LoadState(_)
    )
}

/// (Primary block operation index, incoming ESP byte offset) in program
/// order. Keep repeated reads of a slot but limit the distinct arguments.
/// A zero-extended low byte shares its aligned word with any dword read
/// of the same argument. The emitter must mask such a use to eight bits.
/// A second trip through the primary block could have a different ESP or
/// modified stack, so exclude all internal edges and continuations into it.
pub(super) fn loads(callee: &Region) -> Vec<(usize, u32)> {
    let mut found = Vec::new();
    let Some(&(_, entry)) = callee.entries.iter().find(|&&(pc, _)| pc == callee.pc) else {
        return found;
    };
    if callee.split {
        return found;
    }
    let Some(block) = callee.blocks.get(entry as usize) else {
        return found;
    };
    let ops = &block.ops;
    let mut clobbered = 0u32;
    let mut selected = 0u32;
    for (i, op) in ops.iter().enumerate() {
        match *op {
            Op::Load { size: 4, addr, .. }
            | Op::Load {
                size: 1,
                signed: false,
                addr,
            } => {
                let Some(offset @ 4..=32) = stack(ops, addr) else {
                    continue;
                };
                let bit = 1 << (offset / 4);
                if offset % 4 == 0
                    && clobbered & bit == 0
                    && (selected & bit != 0 || selected.count_ones() < MAX_ARGS)
                {
                    selected |= bit;
                    found.push((i, offset));
                }
            }
            Op::Store {
                size: size @ (1 | 2 | 4),
                addr,
                ..
            } => {
                let Some(at) = stack(ops, addr) else { break };
                for k in 1..=WORDS as u32 {
                    if overlaps(k * 4, at, size) {
                        clobbered |= 1 << k;
                    }
                }
            }
            _ if harmless(op) => {}
            _ => break,
        }
    }
    if !found.is_empty()
        && callee.blocks.iter().any(|b| {
            b.ops.iter().any(|op| match op {
                Op::Br(Target::Block(e)) | Op::BrIf(_, Target::Block(e)) => e.to == entry,
                Op::Call(c) => {
                    c.cont == Some(entry)
                        || matches!(b.ops[c.exit.pc as usize], Op::Const(t) if t == callee.pc)
                }
                _ => false,
            })
        })
    {
        // A recursive call can itself become a backedge in the emitter.
        found.clear();
    }
    found
}

/// Find the last write that can touch any byte of this argument.
/// Unknown pointers, helpers, synchronisation and partial writes all
/// stop the search. A later full write supersedes an earlier clobber.
fn source(ops: &[Op], slot: u32) -> Option<V> {
    for op in ops.iter().rev() {
        if harmless(op) {
            continue;
        }
        let Op::Store {
            size: size @ (1 | 2 | 4),
            addr,
            val,
        } = *op
        else {
            return None;
        };
        let at = stack(ops, addr)?;
        if overlaps(slot, at, size) {
            return (size == 4 && at == slot).then_some(val);
        }
    }
    None
}

/// (Callee load index, caller SSA word) for every proven load, skipping
/// missing or clobbered slots. Even a byte reader requires a full dword
/// store. CALL's implicit return address occupies the first four bytes.
/// The positive aligned offsets selected by loads are disjoint from it
/// even when the stack adjustment wraps.
pub(super) fn inputs(b: &Block, callee: &Region) -> Option<Vec<(usize, V)>> {
    let (Op::Call(c), ops) = b.ops.split_last()? else {
        return None;
    };
    if !matches!(ops[c.exit.pc as usize], Op::Const(pc) if pc == callee.pc) {
        return None;
    }
    let entry_sp = stack(ops, c.exit.state[ESP])?.wrapping_sub(4);
    let mut values = [None; WORDS];
    let mut args = Vec::new();
    for (i, offset) in loads(callee) {
        let value = values[(offset / 4 - 1) as usize]
            .get_or_insert_with(|| source(ops, entry_sp.wrapping_add(offset)));
        if let Some(v) = *value {
            args.push((i, v));
        }
    }
    (!args.is_empty()).then_some(args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::front::tcfn;
    use iced_x86::{Decoder, DecoderOptions};

    fn lower(pc: u32, bytes: &[u8]) -> Region {
        let body: Vec<_> = Decoder::with_ip(32, bytes, pc as u64, DecoderOptions::NONE)
            .into_iter()
            .collect();
        let (r, _) = tcfn::lower(&tcfn::form(pc, &[(pc, &body)]).unwrap());
        crate::ir::verify(&r).unwrap();
        r
    }

    #[test]
    fn pushed_values_and_frame_pointer() {
        // push esi; push eax; call 2000
        let caller = lower(0x1000, &[0x56, 0x50, 0xe8, 0xf9, 0x0f, 0, 0]);
        // push ebp; mov ebp,esp; mov eax,[ebp+8]; mov ecx,[ebp+12];
        // add eax,[ebp+8]; pop ebp; ret 8
        let callee = lower(
            0x2000,
            &[
                0x55, 0x8b, 0xec, 0x8b, 0x45, 8, 0x8b, 0x4d, 12, 0x03, 0x45, 8, 0x5d, 0xc2, 8, 0,
            ],
        );
        let b = &caller.blocks[0];
        let args = inputs(b, &callee).unwrap();
        let regs: Vec<_> = args
            .iter()
            .map(|&(_, v)| match b.ops[v as usize] {
                Op::Param(k) => k,
                _ => panic!("expected the pushed register"),
            })
            .collect();
        assert_eq!(regs, [0, 4, 0]);
        assert_eq!(
            loads(&callee),
            vec![(args[0].0, 4), (args[1].0, 8), (args[2].0, 4)]
        );
        assert_ne!(args[0].0, args[2].0);
        assert_eq!(args[0].1, args[2].1);
        let mut wrong = callee.clone();
        wrong.pc += 1;
        assert!(inputs(b, &wrong).is_none());
        let indirect = lower(0x1000, &[0x56, 0x50, 0xff, 0xd1]);
        assert!(inputs(&indirect.blocks[0], &callee).is_none());
    }

    // Build a caller in which the two definitions of Param(ESP) have
    // different SSA indices. Each store has its own distinct source.
    fn caller(sp: u32, writes: &[(u32, u8)]) -> Block {
        let mut r = lower(0x1000, &[0xe8, 0xfb, 0x0f, 0, 0]);
        let b = &mut r.blocks[0];
        let Op::Call(mut c) = b.ops.pop().unwrap() else {
            unreachable!()
        };
        let mut push = |op| {
            b.ops.push(op);
            b.ops.len() as V - 1
        };
        for &(offset, size) in writes {
            let base = push(Op::Param(6));
            let delta = push(Op::Const(offset));
            let addr = push(Op::Bin(Bin::Add, base, delta));
            let val = push(Op::Param(0));
            push(Op::Store { size, addr, val });
        }
        let base = push(Op::Param(6));
        let offset = push(Op::Const(sp));
        c.exit.state[ESP] = push(Op::Bin(Bin::Add, base, offset));
        push(Op::Call(c));
        crate::ir::verify(&r).unwrap();
        r.blocks.remove(0)
    }

    #[test]
    fn closest_store_must_cover_the_entire_word() {
        let callee = lower(0x2000, &[0x8b, 0x44, 0x24, 4, 0xc3]);
        for sp in [0u32, u32::MAX - 1, 0x8000_0000] {
            for size in [1u8, 2, 4] {
                for delta in -4i32..=4 {
                    let b = caller(sp, &[(sp, 4), (sp.wrapping_add_signed(delta), size)]);
                    let result = inputs(&b, &callee);
                    if delta < 4 && delta + i32::from(size) > 0 && (delta != 0 || size != 4) {
                        assert!(result.is_none());
                    } else {
                        let stores: Vec<_> = b
                            .ops
                            .iter()
                            .filter_map(|op| match op {
                                Op::Store { val, .. } => Some(*val),
                                _ => None,
                            })
                            .collect();
                        assert_eq!(result.unwrap()[0].1, stores[usize::from(delta == 0)]);
                    }
                }
            }
        }
        // The implicit CALL push is not an argument definition.
        assert!(inputs(&caller(2, &[(u32::MAX - 1, 4)]), &callee).is_none());
        for op in [
            Op::Fence,
            Op::Spin(false),
            Op::Store {
                size: 4,
                addr: 0,
                val: 0,
            },
        ] {
            let mut b = caller(0, &[(0, 4)]);
            let end = b.ops.len() - 1;
            b.ops.insert(end, op);
            assert!(inputs(&b, &callee).is_none());
        }
    }

    #[test]
    fn low_byte_requires_a_complete_word() {
        let mut r = lower(
            0x2000,
            &[
                0x8a, 0x44, 0x24, 8, // mov al,[esp+8]
                0x8a, 0x54, 0x24, 9,    // mov dl,[esp+9]
                0x53, // push ebx
                0x8b, 0x5c, 0x24, 12, // mov ebx,[esp+12]
                0x5b, 0xc3,
            ],
        );
        let found = loads(&r);
        assert_eq!(
            found.iter().map(|&(_, off)| off).collect::<Vec<_>>(),
            [8, 8]
        );
        let both = inputs(&caller(0, &[(4, 4)]), &r).unwrap();
        assert_eq!(both[0].1, both[1].1);
        assert_ne!(both[0].0, both[1].0);
        assert!(inputs(&caller(0, &[(4, 1)]), &r).is_none());
        assert!(inputs(&caller(0, &[(4, 4), (7, 1)]), &r).is_none());
        let Op::Load { signed, .. } = &mut r.blocks[0].ops[found[0].0] else {
            unreachable!()
        };
        *signed = true;
        assert_eq!(loads(&r), found[1..]);
    }

    #[test]
    fn later_push_survives_unknown_alias() {
        // push ecx; push eax; mov [ebp-4],eax; push edx; call 2000.
        // The frame pointer may alias either of the first two stores.
        let c = lower(
            0x1000,
            &[0x51, 0x50, 0x89, 0x45, 0xfc, 0x52, 0xe8, 0xf5, 0x0f, 0, 0],
        );
        let r = lower(
            0x2000,
            &[
                0x8b, 0x44, 0x24, 4, 0x8b, 0x4c, 0x24, 8, 0x8b, 0x54, 0x24, 12, 0xc3,
            ],
        );
        let args = inputs(&c.blocks[0], &r).unwrap();
        assert_eq!(args.len(), 1);
        assert_eq!(args[0].0, loads(&r)[0].0);
        assert!(matches!(c.blocks[0].ops[args[0].1 as usize], Op::Param(2)));
    }

    #[test]
    fn reentry_invalidates_incoming_stack_values() {
        // mov eax,[esp+4]; call 2000
        let mut r = lower(0x2000, &[0x8b, 0x44, 0x24, 4, 0xe8, 0xf7, 0xff, 0xff, 0xff]);
        assert!(loads(&r).is_empty());
        let ops = &mut r.blocks[0].ops;
        let Some(Op::Call(c)) = ops.last() else {
            unreachable!()
        };
        let target = c.exit.pc as usize;
        ops[target] = Op::Const(0x3000);
        assert_eq!(loads(&r).len(), 1);
        let Some(Op::Call(c)) = r.blocks[0].ops.last_mut() else {
            unreachable!()
        };
        c.cont = Some(0);
        assert!(loads(&r).is_empty());
    }

    #[test]
    fn only_original_argument_reads_are_forwarded() {
        let callee = lower(
            0x2000,
            &[
                0x8b, 0x04, 0x24, // return address
                0x8b, 0x44, 0x24, 4, // first argument
                0x66, 0x89, 0x44, 0x24, 7, // word crossing arguments 1 and 2
                0x8b, 0x44, 0x24, 4, 0x8b, 0x44, 0x24, 8, 0x8b, 0x44, 0x24, 12, 0x89,
                0x03, // store through unknown ebx
                0x8b, 0x44, 0x24, 16, 0xc3,
            ],
        );
        let offsets = |r| loads(r).into_iter().map(|(_, off)| off).collect::<Vec<_>>();
        assert_eq!(offsets(&callee), [4, 12]);
        assert_eq!(inputs(&caller(0, &[(0, 4)]), &callee).unwrap().len(), 1);
        assert_eq!(
            inputs(&caller(0, &[(0, 4), (8, 4)]), &callee)
                .unwrap()
                .len(),
            2
        );
        let mut body = Vec::new();
        for off in [1, 2, 3, 5, 36, 32, 4, 8, 16, 20, 32] {
            body.extend([0x8b, 0x44, 0x24, off]);
        }
        body.push(0xc3);
        let mut r = lower(0x2000, &body);
        assert_eq!(offsets(&r), [32, 4, 8, 16, 32]);
        r.split = true;
        assert!(loads(&r).is_empty());
        r.split = false;
        let b = &mut r.blocks[0];
        *b.ops.last_mut().unwrap() = Op::Br(Target::Block(Edge {
            to: 0,
            args: [0; NP],
            count: 1,
            poll: None,
        }));
        assert!(loads(&r).is_empty());
    }
}
