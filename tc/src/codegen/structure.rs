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
    code.split(MARK)
        .skip(1)
        .map(|s| u32::from_str_radix(&s[..s.find(MARK_END).unwrap()], 16).unwrap())
        .collect()
}

/// Expand the placeholders of `code`, with `jump` giving each jump's code.
fn expand(
    code: &str,
    else_: &str,
    else_end: &str,
    dispatch: &str,
    mut jump: impl FnMut(u32, &mut String),
) -> String {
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

/// Block code for the dispatcher form; `jump` gives the code for a jump (usually `pc = X;`).
pub fn switch(code: &str, jump: impl Fn(u32) -> String) -> String {
    expand(code, " else { ", " }", "", |t, out| out.push_str(&jump(t)))
}

/// Why a function keeps the dispatcher.
pub type Why = &'static str;

/// A function's graph, from its entry: successors, reverse postorder, dominators, loops.
struct Graph {
    /// Blocks in reverse postorder (blocks not reachable from the entry are left out).
    order: Vec<u32>,
    rpo: HashMap<u32, usize>,
    succs: HashMap<u32, Vec<u32>>,
    preds: Vec<Vec<usize>>,
    idom: Vec<usize>,
    /// Targets of back edges.
    header: Vec<bool>,
    /// Forward jumps to each block, counting every jump in the code.
    forward_in: Vec<usize>,
}

impl Graph {
    fn new(entry: u32, code: &BTreeMap<u32, String>) -> Result<Graph, Why> {
        // Successors (deduplicated, in order) and reverse postorder.
        let mut succs: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&b, c) in code {
            let mut s = targets(c);
            if s.iter().any(|t| !code.contains_key(t)) {
                return Err("jump to a block outside the function");
            }
            let mut seen = Vec::new();
            s.retain(|t| {
                !seen.contains(t) && {
                    seen.push(*t);
                    true
                }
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
        let idom: Vec<usize> = idom.into_iter().map(|d| d.unwrap()).collect();

        // Back edges must go to a dominator (reducible); forward in-edges count every jump in
        // the code, so a block jumped to twice by one predecessor isn't emitted twice.
        let mut g = Graph {
            order,
            rpo,
            succs,
            preds,
            idom,
            header: Vec::new(),
            forward_in: Vec::new(),
        };
        let n = g.order.len();
        let (mut header, mut forward_in) = (vec![false; n], vec![0usize; n]);
        for (k, b) in g.order.iter().enumerate() {
            for t in targets(&code[b]) {
                let j = g.rpo[&t];
                if j <= k {
                    if !g.dominates(j, k) {
                        return Err("irreducible");
                    }
                    header[j] = true;
                } else {
                    forward_in[j] += 1;
                }
            }
        }
        (g.header, g.forward_in) = (header, forward_in);
        Ok(g)
    }

    fn dominates(&self, a: usize, mut b: usize) -> bool {
        loop {
            if a == b {
                return true;
            }
            if b == 0 {
                return false;
            }
            b = self.idom[b];
        }
    }

    /// Blocks inside loops, other than the headers of outermost loops: the ones structured
    /// code can't be entered at (an entry edge to them would make the graph irreducible).
    fn inner(&self) -> Vec<bool> {
        let n = self.order.len();
        let (mut in_loop, mut nested) = (vec![false; n], vec![false; n]);
        for k in 0..n {
            for t in &self.succs[&self.order[k]] {
                let h = self.rpo[t];
                if h > k {
                    continue;
                }
                // The natural loop of back edge k -> h: h, and what reaches k without passing h.
                let mut body = std::collections::HashSet::from([h]);
                let mut work = vec![k];
                while let Some(x) = work.pop() {
                    if body.insert(x) {
                        work.extend(self.preds[x].iter().copied());
                    }
                }
                for x in body {
                    in_loop[x] = true;
                    nested[x] |= x != h;
                }
            }
        }
        (0..n).map(|k| in_loop[k] && nested[k]).collect()
    }
}

/// Address of the entry node `structure` adds (no x86 block can be there).
const ENTRY_NODE: u32 = u32::MAX;

/// Structured code for a function.
pub struct Layout {
    /// The function body (after the prologue).
    pub body: String,
    /// Blocks the body can't be entered at (inside loops, or not reachable from the entry):
    /// entries there need the dispatcher form. Every block, if the layout was asked for the entry only.
    pub inner: Vec<u32>,
}

/// Structured code for a function entered at `entry` whose blocks' code is `code` (with
/// placeholders). `dispatch` leaves the function for `pc` (a computed jump's unknown target).
///
/// `enter`: Some(code for an unknown entry) lays the function out to be entered at any block
/// outside loops, and at the headers of outermost loops, through a `match entry` in an entry
/// node; everything else is in `inner`. These entry edges keep the graph reducible, since
/// they only enter loops at their headers. None: only `entry` (every block is `inner`).
pub fn structure(
    entry: u32,
    code: &BTreeMap<u32, String>,
    dispatch: &str,
    enter: Option<&str>,
) -> Result<Layout, Why> {
    let g = Graph::new(entry, code)?;
    let Some(unknown) = enter else {
        return Ok(Layout {
            body: emit(&g, code, dispatch),
            inner: code.keys().copied().collect(),
        });
    };
    let inner_k = g.inner();
    // Blocks the entry doesn't reach (e.g. after an `int` whose codegen doesn't continue) can
    // still be dispatched to: the dispatcher form has them too.
    let inner: Vec<u32> = code
        .keys()
        .copied()
        .filter(|b| g.rpo.get(b).is_none_or(|&k| inner_k[k]))
        .collect();
    let mut entries: Vec<u32> = g
        .order
        .iter()
        .enumerate()
        .filter(|&(k, _)| !inner_k[k] && k != 0)
        .map(|(_, &b)| b)
        .collect();
    entries.sort();
    let mut node = String::new();
    if !entries.is_empty() {
        node.push_str(&format!("if entry != {entry:#x} {{ match entry {{\n"));
        for b in entries {
            node.push_str(&format!("{b:#x} => {{ {} }}\n", mark(b)));
        }
        node.push_str(&format!("_ => {{ {unknown} }}\n}} }}\n"));
    }
    node.push_str(&mark(entry));
    let mut code = code.clone();
    code.insert(ENTRY_NODE, node);
    let g = Graph::new(ENTRY_NODE, &code)?;
    Ok(Layout {
        body: emit(&g, &code, dispatch),
        inner,
    })
}

fn emit(g: &Graph, code: &BTreeMap<u32, String>, dispatch: &str) -> String {
    let mut children: Vec<Vec<usize>> = vec![Vec::new(); g.order.len()];
    for k in 1..g.order.len() {
        children[g.idom[k]].push(k); // in increasing RPO
    }
    struct Emit<'a> {
        g: &'a Graph,
        code: &'a BTreeMap<u32, String>,
        merge: Vec<bool>,
        children: Vec<Vec<usize>>,
        dispatch: &'a str,
    }
    impl Emit<'_> {
        fn tree(&self, k: usize, out: &mut String) {
            let b = self.g.order[k];
            if self.g.header[k] {
                out.push_str(&format!("'l_{b:x}: loop {{\n"));
            }
            let merges: Vec<usize> = self.children[k]
                .iter()
                .copied()
                .filter(|&c| self.merge[c])
                .collect();
            for &m in merges.iter().rev() {
                out.push_str(&format!("'b_{:x}: {{\n", self.g.order[m]));
            }
            out.push_str(&expand(
                &self.code[&b],
                "\n",
                "",
                self.dispatch,
                |t, out| {
                    let j = self.g.rpo[&t];
                    if j <= k {
                        out.push_str(&format!("continue 'l_{t:x};"));
                    } else if self.merge[j] {
                        out.push_str(&format!("break 'b_{t:x};"));
                    } else {
                        out.push('\n');
                        self.tree(j, out);
                    }
                },
            ));
            for &m in &merges {
                out.push_str("\n}\n");
                self.tree(m, out);
            }
            if self.g.header[k] {
                out.push_str("\nunreachable!()\n}\n");
            }
        }
    }
    let e = Emit {
        g,
        code,
        merge: g.forward_in.iter().map(|&n| n >= 2).collect(),
        children,
        dispatch,
    };
    let mut out = String::new();
    e.tree(0, &mut out);
    // rustfmt rejects trailing whitespace on lines it can't fit (deeply nested ones).
    out.lines()
        .map(|l| l.trim_end())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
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
        let s = structure(1, &c, "D", None).unwrap().body;
        let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            s,
            "'l_1: loop { 'b_4: { a; if c1 { b; break 'b_4; } x; break 'b_4; } d; if c2 { continue 'l_1; } return 0; unreachable!() }"
        );
        assert_eq!(
            switch(&c[&4], |t| format!("pc = {t:#x};")),
            "d; if c2 { pc = 0x1; } else { pc = 0x5; }"
        );
    }

    #[test]
    fn entries() {
        // 1 -> 2 (outermost loop header) <-> 3 (inner), 2 -> 4 -> return.
        let c = code(&[
            (1, &format!("a; {}", mark(2))),
            (2, &format!("b; {}", cond("c", &mark(3), &mark(4)))),
            (3, &format!("x; {}", mark(2))),
            (4, "return 0;"),
        ]);
        let l = structure(1, &c, "D", Some("U")).unwrap();
        assert_eq!(l.inner, vec![3]);
        let s: String = l.body.split_whitespace().collect::<Vec<_>>().join(" ");
        assert_eq!(
            s,
            "'b_4: { 'b_2: { if entry != 0x1 { match entry { 0x2 => { break 'b_2; } 0x4 => { break 'b_4; } _ => { U } } } a; break 'b_2; } 'l_2: loop { b; if c { x; continue 'l_2; } break 'b_4; unreachable!() } } return 0;"
        );
    }

    #[test]
    fn unreachable_block_is_inner() {
        // 3 has no jump to it (only a dispatch could reach it).
        let c = code(&[(1, &mark(2)), (2, "return 0;"), (3, &mark(2))]);
        assert_eq!(structure(1, &c, "D", Some("U")).unwrap().inner, vec![3]);
    }

    #[test]
    fn irreducible() {
        // Two entries into the cycle 2 <-> 3.
        let c = code(&[
            (1, &cond("c", &mark(2), &mark(3))),
            (2, &mark(3)),
            (3, &mark(2)),
        ]);
        assert_eq!(structure(1, &c, "D", None).err(), Some("irreducible"));
    }

    #[test]
    fn same_target_twice() {
        // Both sides go to 2: it is a merge node, not inlined twice.
        let c = code(&[(1, &cond("c", &mark(2), &mark(2))), (2, "return 1;")]);
        let s = structure(1, &c, "D", None).unwrap().body;
        assert_eq!(s.matches("return 1;").count(), 1);
    }
}
