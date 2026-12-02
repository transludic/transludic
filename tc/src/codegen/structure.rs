//! Structured control flow for one function: Rust loops, labeled blocks and ifs instead of
//! the `loop { match pc }` dispatcher, following Ramsey, "Beyond Relooper" (ICFP 2022).
//!
//! Codegen writes each block's code once, with a placeholder (`mark`) wherever it jumps to a
//! block of the same function. `switch` turns the placeholders back into `pc = X;` for the
//! dispatcher form; `structure` turns them into `continue 'l_X` (a loop's back edge),
//! `break 'b_X` (a forward edge to a block with several predecessors, which follows the
//! labeled block the jump leaves), or the target's own code, inline (its only predecessor).
//!
//! The layout comes from the dominator tree, in reverse postorder (RPO):
//! - A block that is the target of a back edge is a loop header: `'l_X: loop { ... }`.
//! - A block's dominator-tree children that have several forward predecessors ("merge
//!   nodes") follow it, each after a labeled block that encloses the code before it:
//!   `'b_M2: { 'b_M1: { X } M1 } M2`, innermost the one first in RPO.
//! - Any other child has the block as its only predecessor and is emitted at the jump.
//!
//! This needs a reducible graph (every back edge goes to a block dominating its source);
//! `structure` reports anything else and the caller keeps the dispatcher. Every placeholder
//! expansion diverges (break/continue/return), so a conditional jump needs no `else`, and a
//! Rust `loop` body never falls off its end (it ends with `unreachable!()` to be sure).

use std::collections::{BTreeMap, HashMap};

const MARK: char = '\u{1}';
const MARK_END: char = '\u{2}';
/// Between a conditional jump's taken and not-taken transfers (`cond`).
const ELSE: char = '\u{3}';
const ELSE_END: char = '\u{4}';
/// Where a computed jump's unknown target leaves the function (`dispatch`).
const DISPATCH: char = '\u{5}';

/// Placeholder for a jump to block `t` of the same function.
pub fn mark(t: u32) -> String {
    format!("{MARK}{t:x}{MARK_END}")
}

/// A two-way branch on `cond` between two transfers (marks or exits).
pub fn cond(cond: &str, taken: &str, not_taken: &str) -> String {
    format!("if {cond} {{ {taken} }}{ELSE}{not_taken}{ELSE_END}")
}

/// After `pc = target;` for a computed jump's target that isn't a known block of the function.
pub fn dispatch() -> String {
    DISPATCH.to_string()
}

/// The jump targets in block code, in order, with repeats.
fn targets(code: &str) -> Vec<u32> {
    code.split(MARK).skip(1).map(|s| u32::from_str_radix(&s[..s.find(MARK_END).unwrap()], 16).unwrap()).collect()
}

/// Expand the placeholders of `code`, with `jump` giving each jump's code.
fn expand(code: &str, else_: &str, else_end: &str, dispatch: &str, mut jump: impl FnMut(u32, &mut String)) -> String {
    let mut out = String::with_capacity(code.len());
    let mut rest = code;
    while let Some(k) = rest.find([MARK, ELSE, ELSE_END, DISPATCH]) {
        out.push_str(&rest[..k]);
        let c = rest[k..].chars().next().unwrap();
        rest = &rest[k + c.len_utf8()..];
        match c {
            MARK => {
                let end = rest.find(MARK_END).unwrap();
                jump(u32::from_str_radix(&rest[..end], 16).unwrap(), &mut out);
                rest = &rest[end + MARK_END.len_utf8()..];
            }
            ELSE => out.push_str(else_),
            ELSE_END => out.push_str(else_end),
            _ => out.push_str(dispatch),
        }
    }
    out.push_str(rest);
    out
}

/// Block code for the dispatcher form: a jump sets pc.
pub fn switch(code: &str) -> String {
    expand(code, " else { ", " }", "", |t, out| out.push_str(&format!("pc = {t:#x};")))
}

/// Why a function keeps the dispatcher.
pub type Why = &'static str;

/// Structured code for a function entered at `entry` whose blocks' code is `code` (with
/// placeholders). `dispatch` leaves the function for `pc` (a computed jump's unknown target).
/// Blocks not reachable from the entry are left out.
pub fn structure(entry: u32, code: &BTreeMap<u32, String>, dispatch: &str) -> Result<String, Why> {
    // Successors (deduplicated, in order) and reverse postorder.
    let mut succs: HashMap<u32, Vec<u32>> = HashMap::new();
    for (&b, c) in code {
        let mut s = targets(c);
        if s.iter().any(|t| !code.contains_key(t)) {
            return Err("jump to a block outside the function");
        }
        let mut seen = Vec::new();
        s.retain(|t| !seen.contains(t) && {
            seen.push(*t);
            true
        });
        succs.insert(b, s);
    }
    let mut order = Vec::new(); // postorder
    let mut visited = std::collections::HashSet::from([entry]);
    let mut stack = vec![(entry, 0usize)];
    while let Some((b, i)) = stack.pop() {
        match succs[&b].get(i) {
            Some(&t) => {
                stack.push((b, i + 1));
                if visited.insert(t) {
                    stack.push((t, 0));
                }
            }
            None => order.push(b),
        }
    }
    order.reverse();
    let rpo: HashMap<u32, usize> = order.iter().enumerate().map(|(k, &b)| (b, k)).collect();

    // Dominators (Cooper, Harvey and Kennedy), on RPO numbers.
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); order.len()];
    for (k, b) in order.iter().enumerate() {
        for t in &succs[b] {
            preds[rpo[t]].push(k);
        }
    }
    let mut idom: Vec<Option<usize>> = vec![None; order.len()];
    idom[0] = Some(0);
    let mut changed = true;
    while changed {
        changed = false;
        for k in 1..order.len() {
            let mut new: Option<usize> = None;
            for &p in &preds[k] {
                if idom[p].is_none() {
                    continue;
                }
                new = Some(match new {
                    None => p,
                    Some(mut a) => {
                        let mut b = p;
                        while a != b {
                            while a > b {
                                a = idom[a].unwrap();
                            }
                            while b > a {
                                b = idom[b].unwrap();
                            }
                        }
                        a
                    }
                });
            }
            if new != idom[k] {
                idom[k] = new;
                changed = true;
            }
        }
    }
    let dominates = |a: usize, mut b: usize| loop {
        if a == b {
            return true;
        }
        if b == 0 {
            return false;
        }
        b = idom[b].unwrap();
    };

    // Back edges must go to a dominator (reducible); forward in-edges count every jump in the
    // code, so a block jumped to twice by one predecessor isn't emitted twice.
    let mut header = vec![false; order.len()];
    let mut forward_in = vec![0usize; order.len()];
    for (k, b) in order.iter().enumerate() {
        for t in targets(&code[b]) {
            let j = rpo[&t];
            if j <= k {
                if !dominates(j, k) {
                    return Err("irreducible");
                }
                header[j] = true;
            } else {
                forward_in[j] += 1;
            }
        }
    }
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); order.len()];
    for k in 1..order.len() {
        children[idom[k].unwrap()].push(k); // in increasing RPO
    }

    struct Emit<'a> {
        order: &'a [u32],
        rpo: &'a HashMap<u32, usize>,
        code: &'a BTreeMap<u32, String>,
        header: &'a [bool],
        merge: Vec<bool>,
        children: &'a [Vec<usize>],
        dispatch: &'a str,
    }
    impl Emit<'_> {
        fn tree(&self, k: usize, out: &mut String) {
            let b = self.order[k];
            if self.header[k] {
                out.push_str(&format!("'l_{b:x}: loop {{\n"));
            }
            let merges: Vec<usize> = self.children[k].iter().copied().filter(|&c| self.merge[c]).collect();
            for &m in merges.iter().rev() {
                out.push_str(&format!("'b_{:x}: {{\n", self.order[m]));
            }
            out.push_str(&expand(&self.code[&b], "\n", "", self.dispatch, |t, out| {
                let j = self.rpo[&t];
                if j <= k {
                    out.push_str(&format!("continue 'l_{t:x};"));
                } else if self.merge[j] {
                    out.push_str(&format!("break 'b_{t:x};"));
                } else {
                    out.push('\n');
                    self.tree(j, out);
                }
            }));
            for &m in &merges {
                out.push_str("\n}\n");
                self.tree(m, out);
            }
            if self.header[k] {
                out.push_str("\nunreachable!()\n}\n");
            }
        }
    }
    let e = Emit {
        order: &order,
        rpo: &rpo,
        code,
        header: &header,
        merge: forward_in.iter().map(|&n| n >= 2).collect(),
        children: &children,
        dispatch,
    };
    let mut out = String::new();
    e.tree(0, &mut out);
    // rustfmt rejects trailing whitespace on lines it can't fit (deeply nested ones).
    Ok(out.lines().map(|l| l.trim_end()).collect::<Vec<_>>().join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(blocks: &[(u32, &str)]) -> BTreeMap<u32, String> {
        blocks.iter().map(|&(b, c)| (b, c.to_string())).collect()
    }

    #[test]
    fn if_else_loop() {
        // 1: loop header; 2/3 the two sides of an if; 4 the merge, which loops back or exits to 5.
        let c = code(&[
            (1, &format!("a; {}", cond("c1", &mark(2), &mark(3)))),
            (2, &format!("b; {}", mark(4))),
            (3, &format!("x; {}", mark(4))),
            (4, &format!("d; {}", cond("c2", &mark(1), &mark(5)))),
            (5, "return 0;"),
        ]);
        let s = structure(1, &c, "D").unwrap();
        let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            s,
            "'l_1: loop { 'b_4: { a; if c1 { b; break 'b_4; } x; break 'b_4; } d; if c2 { continue 'l_1; } return 0; unreachable!() }"
        );
        assert_eq!(switch(&c[&4]), "d; if c2 { pc = 0x1; } else { pc = 0x5; }");
    }

    #[test]
    fn irreducible() {
        // Two entries into the cycle 2 <-> 3.
        let c = code(&[(1, &cond("c", &mark(2), &mark(3))), (2, &mark(3)), (3, &mark(2))]);
        assert_eq!(structure(1, &c, "D"), Err("irreducible"));
    }

    #[test]
    fn same_target_twice() {
        // Both sides go to 2: it is a merge node, not inlined twice.
        let c = code(&[(1, &cond("c", &mark(2), &mark(2))), (2, "return 1;")]);
        let s = structure(1, &c, "D").unwrap();
        assert_eq!(s.matches("return 1;").count(), 1);
    }
}
