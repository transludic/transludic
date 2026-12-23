//! Register contracts at a direct guest CALL. A block's parameters are its
//! incoming register file. Merely passing parameter k on as k is neither a
//! use nor a definition. Do not assume a platform ABI or trust a saved
//! register reloaded from guest memory to still hold its old value.

use super::*;

const ALL: u32 = (1 << NP) - 1;
const GPRS: u32 = ALL & !(1 << P_FLAGS | 1 << 6);

#[derive(Clone, Copy, Debug)]
pub(super) struct Summary {
    pub live: u32,
    pub may: u32,
    pub must: u32,
}

impl Summary {
    /// A CALL itself writes ESP and clears flags at the primary entry.
    pub fn preserved(self) -> u32 {
        GPRS & !self.may
    }

    pub fn overwritten(self) -> u32 {
        GPRS & self.must & !self.live
    }
}

#[derive(Clone, Copy)]
struct Defs {
    may: u32,
    must: u32,
}

impl Defs {
    fn join(self, slot: &mut Option<Self>) -> bool {
        if let Some(prev) = slot {
            let old = *prev;
            prev.may |= self.may;
            prev.must &= self.must;
            old.may != prev.may || old.must != prev.must
        } else {
            *slot = Some(self);
            true
        }
    }
}

/// Absence means the full CPU can be observed. A call, poll, helper, trap,
/// side exit or implicit state access is a barrier. Start only at the
/// resolved primary PC, never at one of the alternate dispatch entries.
pub(super) fn summary(r: &Region) -> Option<Summary> {
    if r.split || r.blocks.len() > 64 {
        return None;
    }
    let entry = r.entries.iter().find(|e| e.0 == r.pc)?.1 as usize;
    let mut incoming = vec![None; r.blocks.len()];
    let mut work = vec![entry];
    incoming[entry] = Some(Defs { may: 0, must: 0 });
    let mut returns = None;
    let mut live = 0;
    while let Some(i) = work.pop() {
        let block = &r.blocks[i];
        let before = incoming[i]?;
        let mut read = |v: V| {
            if let Op::Param(k) = block.ops[v as usize] {
                live |= (1 << k) & !before.must;
            }
        };
        for op in &block.ops {
            let target = match op {
                Op::Br(t) => t,
                Op::BrIf(cond, t) => {
                    read(*cond);
                    t
                }
                Op::Param(_) | Op::Const(_) => continue,
                Op::Load { .. }
                | Op::Store { .. }
                | Op::Bin(..)
                | Op::Eqz(_)
                | Op::Popcnt(_)
                | Op::Select(..) => {
                    x87win::inputs(op, &mut read);
                    continue;
                }
                _ => return None,
            };
            let args = match target {
                Target::Block(e) if e.poll.is_none() => &e.args,
                Target::Out(x) if x.kind == EXIT_RET => {
                    read(x.pc);
                    &x.state
                }
                _ => return None,
            };
            let changed = changed_args(block, args);
            for (k, &v) in args.iter().enumerate() {
                if changed & (1 << k) != 0 {
                    read(v);
                }
            }
            let after = Defs {
                may: before.may | changed,
                must: before.must | changed,
            };
            match target {
                Target::Block(e) => {
                    if after.join(&mut incoming[e.to as usize]) {
                        work.push(e.to as usize);
                    }
                }
                Target::Out(_) => {
                    after.join(&mut returns);
                }
            }
        }
    }
    let Defs { may, must } = returns?;
    Some(Summary { live, may, must })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_register_flow() {
        // ECX conditional, EDX read to define EAX, EBX modified on
        // one arm only. A backedge can define ECX after its first use.
        let params = || (0..NP as u32).map(Op::Param).collect::<Vec<_>>();
        let same: [V; NP] = std::array::from_fn(|i| i as V);
        let edge = |to, args| {
            Target::Block(Edge {
                to,
                args,
                count: 0,
                poll: None,
            })
        };
        let mut entry = params();
        let mut arm = same;
        arm[3] = 2;
        entry.push(Op::BrIf(1, edge(1, arm)));
        entry.push(Op::Br(edge(1, same)));
        let mut body = params();
        let mut again = same;
        again[1] = 3;
        body.push(Op::BrIf(1, edge(1, again)));
        let mut state = same;
        state[0] = 2;
        body.push(Op::Br(Target::Out(Exit {
            kind: EXIT_RET,
            pc: 6,
            at: 0,
            count: 0,
            frame: 0,
            next: 0,
            state,
        })));
        let mut r = Region {
            entries: vec![(0, 0), (1, 1)],
            blocks: vec![Block { pc: 0, ops: entry }, Block { pc: 1, ops: body }],
            ..Region::default()
        };
        let s = summary(&r).unwrap();
        assert_eq!(s.live, (1 << 1) | (1 << 2) | (1 << 3) | (1 << 6));
        assert_eq!(s.may, 1 | (1 << 1) | (1 << 3));
        assert_eq!(s.must, 1);
        assert_eq!(s.overwritten(), 1);
        assert_eq!(s.preserved(), GPRS & !s.may);
        r.split = true;
        assert!(summary(&r).is_none());
        r.split = false;
        r.blocks[1].ops.insert(NP, Op::LoadState(S_FLAGS));
        assert!(summary(&r).is_none());
    }
}
