//! Which blocks of a tc function its entry switch lists (tc codegen/kept.rs decides).
//!
//! `Region::entries` names every block: a plan that asks what may resume in the function goes on
//! using it, and is right for any part of it. The switch lists less: the kept entries (`Kept`),
//! and the pcs the module enters the function at itself, where a specialized body gives up and
//! goes on in the general one with a constant pc. Those are read off the module's own text, so
//! no plan has to say which it uses. The first emission lists the ones above the switch; if the
//! rest of the module names another, it is emitted again with that one too.
use super::*;
use std::cell::RefCell;
use std::collections::BTreeSet;

/// The entries of one function of a module.
pub(super) struct Narrow<'a> {
    /// The function.
    pub pc: u32,
    /// Kept entries, and pcs an earlier emission of the module was found to use.
    pub enter: &'a BTreeSet<u32>,
    /// What the emitted switches of the function have in common.
    pub cases: RefCell<Option<BTreeSet<u32>>>,
    /// Constant entry pcs recorded during emission of this function's bodies.
    pub used: RefCell<BTreeSet<u32>>,
}

impl Narrow<'_> {
    /// The entries of `r` its switch lists, with their places in `r.entries`, from `self.enter`
    /// and the constant entry pcs recorded in `self.used` so far.
    pub fn select(&self, r: &Region, entries: &[(u32, B)]) -> Vec<(usize, u32, B)> {
        let used = self.used.borrow();
        let kept = |pc: &u32| self.enter.contains(pc) || used.contains(pc);
        let first = r.entries.len() - entries.len();
        let list: Vec<(usize, u32, B)> = entries
            .iter()
            .enumerate()
            .filter(|(_, (pc, _))| kept(pc))
            .map(|(i, &(pc, b))| (first + i, pc, b))
            .collect();
        let mut cases: BTreeSet<u32> = list.iter().map(|e| e.1).collect();
        // Entered by a compare ahead of the switch.
        cases.extend(r.entries.iter().take(first).map(|e| e.0));
        let mut seen = self.cases.borrow_mut();
        *seen = Some(match seen.take() {
            None => cases,
            Some(s) => s.intersection(&cases).copied().collect(),
        });
        list
    }

    /// The pcs of `r` that emission recorded in `self.used` and a switch doesn't list.
    pub fn missing(&self, r: &Region) -> BTreeSet<u32> {
        let cases = self.cases.borrow();
        let Some(cases) = &*cases else {
            return BTreeSet::new();
        };
        let used = self.used.borrow();
        r.entries
            .iter()
            .map(|e| e.0)
            .filter(|pc| !cases.contains(pc) && used.contains(pc))
            .collect()
    }
}

/// Parse an LLVM integer operand string (signed or unsigned decimal) as a guest PC.
/// Returns `None` for SSA values (`%...`) or `poison`.
pub(super) fn parse_const_pc(s: &str) -> Option<u32> {
    s.parse::<i64>().ok().map(|n| n as u32)
}

/// Every integer constant of `text`, outside the switches and compares on the entry pc.
fn constants(text: &str) -> impl Iterator<Item = i64> + '_ {
    let lines = text.lines().filter(|l| {
        let l = l.trim_start();
        !l.starts_with("switch i32 %pc_in,") && !l.starts_with("%primary = icmp")
    });
    lines.flat_map(|l| {
        // Words of what names and numbers are made of; `%b12`, `i32`, `!5` and `0x3F..` aren't
        // numbers.
        l.split(|c: char| !(c.is_ascii_alphanumeric() || "%@!_.-#$\"".contains(c)))
            .filter(|w| w.starts_with(|c: char| c == '-' || c.is_ascii_digit()))
            .filter_map(|w| w.parse().ok())
    })
}

/// The pc a constant holds: a guest address, printed signed or unsigned, or an exit word with
/// one (kind << 32 | pc).
fn pc_of(n: i64) -> u32 {
    n as u32
}

/// A line that only keeps or compares a constant: the return address a call pushes, and the
/// check that it came back there. Nothing is entered by either.
fn keeps_or_compares(l: &str) -> bool {
    l.trim_start().starts_with("store ") || l.contains(" = icmp ")
}

/// Which of `pcs` a constant in `text` names.
pub(super) fn named(text: &str, pcs: &BTreeSet<u32>) -> BTreeSet<u32> {
    if pcs.is_empty() {
        return BTreeSet::new();
    }
    let lines = text.lines().filter(|l| !keeps_or_compares(l));
    lines
        .flat_map(constants)
        .map(pc_of)
        .filter(|pc| pcs.contains(pc))
        .collect()
}

/// The constant pcs a module of tc's hands to another function, to dispatch or to its caller
/// for either: tc checks that each is an entry (kept.rs `need`). A call by name goes through
/// the resolver, which has the pc before the module does.
pub fn handed(ll: &str) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    for l in ll.lines() {
        for name in [
            "@tcir_dispatch(",
            "@tcir_call(",
            "@tcir_jump(",
            "@tcir_ret_dispatch(",
        ] {
            if let Some((_, args)) = l.split_once(name) {
                out.extend(constants(args).map(pc_of));
            }
        }
    }
    let kind = |n: &i64| u32::try_from(n >> 32).unwrap_or(u32::MAX);
    let jump = |n: &i64| [EXIT_JUMP, EXIT_NEXT, EXIT_UNWIND].contains(&kind(n));
    // (A kind alone is the second half of what follows.)
    out.extend(constants(ll).filter(jump).map(pc_of).filter(|&pc| pc != 0));
    // As `ret_tc` writes one: the pc widened, then the kind above it.
    let mut wide: Option<(&str, u32)> = None;
    for l in ll.lines() {
        let l = l.trim_start();
        if let Some((_, rest)) = l.split_once(" = or i64 ")
            && let Some((name, pc)) = wide
            && let Some(k) = rest.strip_prefix(name).and_then(|r| r.strip_prefix(", "))
            && k.parse().is_ok_and(|k| jump(&k))
        {
            out.insert(pc);
        }
        wide = l.split_once(" = zext i32 ").and_then(|(name, rest)| {
            let n: i64 = rest.strip_suffix(" to i64")?.parse().ok()?;
            Some((name, pc_of(n)))
        });
    }
    out
}

/// Cross-check the emission-time recorded `handed` set against the text-scanning oracle `handed`
/// (plus the trailing `pc` argument of `@tcir_ret_jump` calls on non-packed register rows).
/// Non-packed targets must match exactly; ARM64 packed `Row::ret` hides constant exit PCs behind
/// `shl` so the recorded set is a superset of what the text scan can see.
#[cfg(test)]
pub(super) fn verify_handed(ll: &str, recorded: &BTreeSet<u32>, packed: bool) {
    let mut oracle = handed(ll);
    if !packed {
        for l in ll.lines() {
            if !l.starts_with("define ")
                && !l.starts_with("declare ")
                && let Some((_, args)) = l.split_once("@tcir_ret_jump(")
                && let Some((inside, _)) = args.split_once(')')
                && let Some(last) = inside.rsplit(',').next()
                && let Some(val) = last.trim().strip_prefix("i32 ")
                && let Some(pc) = parse_const_pc(val.trim())
            {
                oracle.insert(pc);
            }
        }
        assert_eq!(
            recorded,
            &oracle,
            "recorded handed PCs differ from text oracle: missing={:?}, extra={:?}",
            oracle.difference(recorded).collect::<Vec<_>>(),
            recorded.difference(&oracle).collect::<Vec<_>>()
        );
    } else {
        assert!(
            recorded.is_superset(&oracle),
            "recorded handed PCs missed oracle PCs on packed target: missing {:?} (recorded={recorded:?}, oracle={oracle:?})",
            oracle.difference(recorded).collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_const_pc_handles_signed_unsigned_and_non_constants() {
        assert_eq!(parse_const_pc("4198400"), Some(0x401000));
        assert_eq!(parse_const_pc("-1"), Some(0xffff_ffff));
        assert_eq!(parse_const_pc("2147483648"), Some(0x8000_0000));
        assert_eq!(parse_const_pc("-2147483648"), Some(0x8000_0000));
        assert_eq!(parse_const_pc("0"), Some(0));
        assert_eq!(parse_const_pc("%b0_v1"), None);
        assert_eq!(parse_const_pc("poison"), None);
    }

    #[test]
    fn verify_handed_matches_oracle_non_packed_and_packed() {
        let ll = format!(
            "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {{\n  %a = call i32 @tcir_dispatch(ptr %st, i32 4096)\n  %z = zext i32 8192 to i64\n  %w = or i64 %z, {}\n  ret i64 %w\n}}\n",
            u64::from(EXIT_JUMP) << 32
        );
        let rec: BTreeSet<u32> = [0x1000, 0x2000].into_iter().collect();
        verify_handed(&ll, &rec, false);
        let packed_rec: BTreeSet<u32> = [0x1000, 0x2000, 0x3000].into_iter().collect();
        verify_handed(&ll, &packed_rec, true);
    }

    #[test]
    #[should_panic(expected = "recorded handed PCs differ from text oracle")]
    fn verify_handed_catches_omitted_pc() {
        let ll = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %a = call i32 @tcir_dispatch(ptr %st, i32 4096)\n  ret i64 0\n}\n";
        let omitted = BTreeSet::new();
        verify_handed(ll, &omitted, false);
    }

    #[test]
    #[should_panic(expected = "recorded handed PCs differ from text oracle")]
    fn verify_handed_catches_omitted_ret_jump_pc() {
        let ll = "define hidden { i32, double } @tr_1000(i32 %eax, ptr %st, ptr %mem, i32 %pc_in) {\n  %rj = call x86_regcallcc { i32, double } @tcir_ret_jump(i32 %eax, ptr %st, ptr %mem, i32 68608)\n  ret { i32, double } %rj\n}\n";
        let omitted = BTreeSet::new();
        verify_handed(ll, &omitted, false);
    }

    #[test]
    #[should_panic(expected = "recorded handed PCs missed oracle PCs on packed target")]
    fn verify_handed_packed_catches_omitted_pc() {
        let ll = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %a = call i64 @tcir_jump(ptr %st, i32 4096)\n  ret i64 %a\n}\n";
        let omitted = BTreeSet::new();
        verify_handed(ll, &omitted, true);
    }

    #[test]
    fn narrow_select_and_missing_use_recorded_set() {
        let r = Region {
            pc: 0x1000,
            entries: vec![(0x1000, 0), (0x1010, 1), (0x1020, 2)],
            ..Region::default()
        };
        let enter: BTreeSet<u32> = [0x1000].into_iter().collect();
        let narrow = Narrow {
            pc: 0x1000,
            enter: &enter,
            cases: RefCell::new(None),
            used: RefCell::new([0x1010].into_iter().collect()),
        };
        let sel = narrow.select(&r, &r.entries);
        let pcs: Vec<u32> = sel.iter().map(|e| e.1).collect();
        assert_eq!(pcs, vec![0x1000, 0x1010]);
        assert!(narrow.missing(&r).is_empty());
        // Recording another entry PC after select causes missing() to request re-emission.
        narrow.used.borrow_mut().insert(0x1020);
        assert_eq!(narrow.missing(&r), [0x1020].into_iter().collect());
    }

    #[test]
    #[should_panic(expected = "narrow missing omitted entry")]
    fn narrow_catches_omitted_pc_against_named_oracle() {
        let r = Region {
            pc: 0x1000,
            entries: vec![(0x1000, 0), (0x1010, 1)],
            ..Region::default()
        };
        let enter: BTreeSet<u32> = [0x1000].into_iter().collect();
        let narrow = Narrow {
            pc: 0x1000,
            enter: &enter,
            cases: RefCell::new(None),
            used: RefCell::new(BTreeSet::new()),
        };
        let _ = narrow.select(&r, &r.entries);
        let ll = "  %r = tail call i64 @t_1000_resume(ptr %st, ptr %mem, i32 4112)\n";
        let recorded_missing = narrow.missing(&r);
        let cases = narrow.cases.borrow();
        let unkept: BTreeSet<u32> = r
            .entries
            .iter()
            .map(|e| e.0)
            .filter(|pc| !cases.as_ref().unwrap().contains(pc))
            .collect();
        let oracle_missing = named(ll, &unkept);
        assert!(
            recorded_missing.is_superset(&oracle_missing),
            "narrow missing omitted entry: recorded={recorded_missing:?}, oracle={oracle_missing:?}"
        );
    }
}
