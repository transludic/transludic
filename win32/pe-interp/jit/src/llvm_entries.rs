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
        // H278 + H305: `@tcir_ret_jump` carries all 8 guest registers alongside `(ptr st, ptr mem,
        // i32 pc)`; extract only its `pc` argument (immediately following the two `ptr` args) so
        // constant register operands are never mistaken for handed PCs.
        if let Some((_, args)) = l.split_once("@tcir_ret_jump(")
            && let Some(pc_arg) = args
                .split(')')
                .next()
                .into_iter()
                .flat_map(|a| a.split(','))
                .skip_while(|a| !a.trim_start().starts_with("ptr "))
                .nth(2)
        {
            out.extend(constants(pc_arg).map(pc_of));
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

/// Cross-check the emission-time recorded `handed` set against the text-scanning oracle `handed`.
/// Non-packed targets must match exactly; ARM64 packed `Row::ret` hides constant exit PCs behind
/// `shl` so the recorded set is a superset of what the text scan can see.
#[cfg(test)]
pub(super) fn verify_handed(ll: &str, recorded: &BTreeSet<u32>, packed: bool) {
    let oracle = handed(ll);
    if !packed {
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

/// Cross-check the emission-time `Narrow` switch cases against the legacy text-scanning oracle:
/// 1. Every key of `@frame_{r.pc:x}` (when emitted) that is an entry of `r` must appear in the
///    final switch (catches H542 owner-resume omissions).
/// 2. Every entry PC of `r` found in `ll` by legacy `named()`, minus an explicit enumerated list
///    of accepted false-positive line kinds, must appear in the final switch (catches H544
///    forgotten `narrow(pc)` sites).
#[cfg(test)]
pub(super) fn verify_narrow(r: &Region, ll: &str, cases: Option<&BTreeSet<u32>>) {
    let all_entries: BTreeSet<u32> = r.entries.iter().map(|e| e.0).collect();

    // 1. Every key in `@frame_{r.pc:x}` that is an entry of `r` must be in `cases`.
    let frame_def = format!("define internal i64 @frame_{:x}(", r.pc);
    if let Some((_, rest)) = ll.split_once(&frame_def)
        && let Some((body, _)) = rest.split_once("\n}")
    {
        let mut frame_pcs = BTreeSet::new();
        for l in body.lines() {
            let t = l.trim_start();
            if let Some(after) = t.strip_prefix("i32 ")
                && let Some((num, _)) = after.split_once(", label %")
                && let Some(pc) = parse_const_pc(num.trim())
                && all_entries.contains(&pc)
            {
                frame_pcs.insert(pc);
            }
        }
        if !frame_pcs.is_empty() {
            let frame_called = ll.contains(&format!("call i64 @frame_{:x}(", r.pc));
            if let Some(cases) = cases {
                let missing: Vec<u32> = frame_pcs.difference(cases).copied().collect();
                assert!(
                    missing.is_empty(),
                    "Narrow switch for {:x} omitted @frame_{:x} keys: {missing:x?} (cases={cases:x?})",
                    r.pc,
                    r.pc
                );
            } else if frame_called {
                panic!(
                    "function {:x} calls @frame_{:x} with keys {frame_pcs:x?} but emitted no narrowed switch",
                    r.pc, r.pc
                );
            }
        }
    }

    let Some(cases) = cases else {
        return;
    };
    let unkept: BTreeSet<u32> = all_entries.difference(cases).copied().collect();
    if unkept.is_empty() {
        return;
    }

    let is_accepted_false_positive = |line: &str| -> bool {
        let l = line.trim_start();
        if keeps_or_compares(l)
            || l.starts_with("switch i32 %pc_in,")
            || l.starts_with("%primary = icmp")
        {
            return true;
        }
        // Attention poll PC (in-place poll; never enters the switch).
        if l.contains("@tcir_attn_slow(") {
            return true;
        }
        // Return address passed as `%dead_return` to `@t_X_ret` or `@t_X_fast`, or in
        // `call_primary`'s return PC phi.
        if (l.contains("call i64 @t_") && l.contains("_ret("))
            || (l.contains("call { i32, i32 } @t_") && l.contains("_fast("))
            || l.contains(" = phi ")
        {
            return true;
        }
        // Runtime helper calls (not switch entries).
        if [
            "@tcir_divide_error(",
            "@tcir_leave(",
            "@tcir_trap(",
            "@tcir_ret_flags_trap(",
            "@tcir_finish(",
            "@tcir_entry_hook(",
            "@tcir_call_nested(",
            "@tcir_call_skipped(",
            "@tcir_dispatch(",
            "@tcir_call(",
            "@tcir_jump(",
            "@tcir_ret_dispatch(",
            "@tcir_ret_jump(",
            "@tcir_left(",
            "@tcir_real_",
            "@tcir_dos(",
            "@tcir_vga_",
        ]
        .iter()
        .any(|h| l.contains(h))
        {
            return true;
        }
        // Indirect-jump or predicted-call switches (not `%pc_in`); `@frame_X` keys were already
        // checked above.
        if l.starts_with("switch i32 ") || (l.starts_with("i32 ") && l.contains(", label %")) {
            return true;
        }
        // Pure scalar/ALU/GEP/select/zext instructions holding a guest `Op::Const`.
        [
            " = add ",
            " = sub ",
            " = mul ",
            " = and ",
            " = or ",
            " = xor ",
            " = shl ",
            " = lshr ",
            " = ashr ",
            " = select ",
            " = zext ",
            " = getelementptr ",
            " = insertelement ",
            " = insertvalue ",
        ]
        .iter()
        .any(|op| l.contains(op))
    };

    for line in ll.lines() {
        if is_accepted_false_positive(line) {
            continue;
        }
        for pc in constants(line).map(pc_of) {
            assert!(
                !unkept.contains(&pc),
                "Narrow switch for {:x} omitted entry {pc:#x} referenced by line: {line}",
                r.pc
            );
        }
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
    #[should_panic(expected = "omitted @frame_1000 keys")]
    fn verify_narrow_catches_omitted_frame_key() {
        let r = Region {
            pc: 0x1000,
            entries: vec![(0x1000, 0), (0x1010, 1)],
            ..Region::default()
        };
        let ll = "define internal i64 @frame_1000(i32 %pc, i32 %sp, i32 %bp) noinline {\n  switch i32 %pc, label %unknown [\n    i32 4112, label %at4112\n    i32 4096, label %start\n  ]\n}\n";
        let cases: BTreeSet<u32> = [0x1000].into_iter().collect();
        verify_narrow(&r, ll, Some(&cases));
    }

    #[test]
    #[should_panic(expected = "omitted entry 0x1010 referenced by line")]
    fn verify_narrow_catches_omitted_resume_pc() {
        let r = Region {
            pc: 0x1000,
            entries: vec![(0x1000, 0), (0x1010, 1)],
            ..Region::default()
        };
        let ll = "  %r = tail call i64 @t_1000_resume(ptr %st, ptr %mem, i32 4112)\n";
        let cases: BTreeSet<u32> = [0x1000].into_iter().collect();
        verify_narrow(&r, ll, Some(&cases));
    }

    /// H278 + H305: register bodies emit `@tcir_ret_jump(` (not `@tcir_ret_dispatch(`) with all 8
    /// guest registers beside `(ptr st, ptr mem, i32 pc)`; `handed` must extract only the `pc`
    /// argument on both leading-state (x86-64/aarch64) and trailing-state (wasm32) call lines,
    /// without picking up constant register operands.
    #[test]
    fn handed_extracts_tcir_ret_jump_targets() {
        // Real x86-64 register-body call line (leading state: ptr %st, ptr %mem, i32 pc, unused, regs)
        // and real wasm32 register-body call line (trailing state: regs, ptr %st, ptr %mem, i32 pc).
        let ll = "\
  %rj1 = call ccc { i64, i64, i64, i64, i64, i64, i64, i64, ptr, ptr, i64, double } @tcir_ret_jump(ptr %st, ptr %mem, i32 4198432, i64 poison, i64 poison, i64 poison, i32 4198480, i32 %ecx, i32 %edx, i32 %ebx, i32 %esp, i32 %ebp, i32 %esi, i32 %edi)\n\
  %rj2 = call { i32, i32, i32, i32, i32, i32, i32, i32, ptr, ptr, i64, double } @tcir_ret_jump(i32 4198496, i32 %ecx, i32 %edx, i32 %ebx, i32 %esp, i32 %ebp, i32 %esi, i32 %edi, ptr %st, ptr %mem, i32 4198448)\n\
  %w2 = call i64 @tcir_ret_dispatch(ptr %st, i32 4198464)\n\
  %rj3 = call ccc { i64, i64, i64, i64, i64, i64, i64, i64, ptr, ptr, i64, double } @tcir_ret_jump(ptr %st, ptr %mem, i32 %dyn, i64 poison, i32 4198512, i32 %ecx, i32 %edx, i32 %ebx, i32 %esp, i32 %ebp, i32 %esi, i32 %edi)\n";
        let got = handed(ll);
        assert!(
            got.contains(&0x401020),
            "missing x86-64 @tcir_ret_jump pc: {got:x?}"
        );
        assert!(
            got.contains(&0x401030),
            "missing wasm32 @tcir_ret_jump pc: {got:x?}"
        );
        assert!(
            got.contains(&0x401040),
            "missing @tcir_ret_dispatch pc: {got:x?}"
        );
        for reg_const in [0x401050u32, 0x401060, 0x401070] {
            assert!(
                !got.contains(&reg_const),
                "H305: register constant {reg_const:#x} on @tcir_ret_jump must not be treated as a pc: {got:x?}"
            );
        }
    }
}
