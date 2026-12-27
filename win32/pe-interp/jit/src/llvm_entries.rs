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
}

impl Narrow<'_> {
    /// The entries of `r` its switch lists, with their places in `r.entries`. `text`: the
    /// module so far.
    pub fn select(&self, r: &Region, entries: &[(u32, B)], text: &str) -> Vec<(usize, u32, B)> {
        let all = entries.iter().map(|e| e.0).collect();
        let used = named(text, &all);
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

    /// The pcs of `r` that `text`, the whole module, names and a switch doesn't list.
    pub fn missing(&self, r: &Region, text: &str) -> BTreeSet<u32> {
        let cases = self.cases.borrow();
        let Some(cases) = &*cases else {
            return BTreeSet::new();
        };
        let all = r.entries.iter().map(|e| e.0);
        named(text, &all.filter(|pc| !cases.contains(pc)).collect())
    }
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

#[cfg(test)]
mod tests {
    use super::handed;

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
