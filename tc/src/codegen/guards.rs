//! Guarded direct calls at indirect call sites: where a `call reg/mem` is expected to reach a
//! known function, tc emits `match target { A => f_A(ctx, A), _ => ctx.dispatch(target) }`.
//! The guard keeps the site exact whatever the target turns out to be; a hit skips the
//! dispatch lookup and the indirect call, reloads only the registers the callee's summary says
//! it changes, and lets LLVM inline small callees.
//!
//! A target in another module of the program is called through that module crate's `exports`
//! (#[inline] wrappers, so the call is direct after inlining), if the crates can depend on each
//! other (`callable`).
//!
//! The expected targets come from a call profile (`TC_CALL_GUARDS=<file>`): the counts that a
//! run of a TC_CALL_PROFILE=1 build wrote (runtime::call_profile, `kind site target count`
//! lines). A site gets guards for the targets that took at least 1/8 of its calls, at most
//! MAX_GUARDS of them (a call through a register-indexed table: TABLE_GUARDS, at least 1/32
//! each), if it made at least MIN_CALLS calls; the rest of the profile is ignored, so a profile
//! from another run of the program only moves where guards are. Calls through another module's
//! import table slots (`call [__imp_X]`) need no profile: tc knows what the loader puts there.

use std::collections::HashMap;

use crate::layout::Layout;

const MAX_GUARDS: usize = 2;
/// A call through a table indexed by a register (`call [reg*4+table]`, e.g. UnrealScript's
/// GNatives[] in UObject::ProcessInternal) reaches many targets, none of them most of the
/// time: such a site gets up to this many guards, each for at least 1/32 of its calls.
const TABLE_GUARDS: usize = 12;
const MIN_CALLS: u64 = 1000;

/// Indirect call site -> expected targets and their share of its calls, most frequent first
/// (all a site's guards could use; `pick` chooses).
pub fn load() -> HashMap<u32, Vec<(u32, f64)>> {
    let Ok(path) = std::env::var("TC_CALL_GUARDS") else {
        return HashMap::new();
    };
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("TC_CALL_GUARDS={path}: {e}"));
    let mut sites: HashMap<u32, Vec<(u64, u32)>> = HashMap::new();
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [kind, site, target, count] = f[..] else {
            continue;
        };
        let (Ok(site), Ok(target), Ok(count)) = (
            u32::from_str_radix(site, 16),
            u32::from_str_radix(target, 16),
            count.parse::<u64>(),
        ) else {
            continue;
        };
        if kind == "0" {
            sites.entry(site).or_default().push((count, target));
        }
    }
    sites
        .into_iter()
        .filter_map(|(site, mut t)| {
            let total: u64 = t.iter().map(|(n, _)| n).sum();
            t.sort_by(|a, b| b.cmp(a));
            let keep: Vec<(u32, f64)> = t
                .iter()
                .take(TABLE_GUARDS)
                .filter(|(n, _)| *n * 32 >= total)
                .map(|&(n, a)| (a, n as f64 / total as f64))
                .collect();
            (total >= MIN_CALLS && !keep.is_empty()).then_some((site, keep))
        })
        .collect()
}

/// A site's guards (from `load`): the targets with at least 1/8 of its calls, two at most, or
/// at a table call TABLE_GUARDS.
pub fn pick(targets: &[(u32, f64)], table: bool) -> impl Iterator<Item = u32> + '_ {
    let (max, min) = if table {
        (TABLE_GUARDS, 1.0 / 32.0)
    } else {
        (MAX_GUARDS, 1.0 / 8.0)
    };
    targets
        .iter()
        .take(max)
        .filter(move |&&(_, share)| share >= min)
        .map(|&(a, _)| a)
}

/// `call [reg*scale+disp]`: through a table indexed by a register.
pub fn is_table_call(x: &iced_x86::Instruction) -> bool {
    x.op0_kind() == iced_x86::OpKind::Memory
        && x.memory_base() == iced_x86::Register::None
        && x.memory_index() != iced_x86::Register::None
}

/// The layout module containing `addr`.
pub fn module_at(l: &Layout, addr: u32) -> Option<usize> {
    l.modules
        .iter()
        .position(|m| addr.wrapping_sub(m.base) < m.size)
}

/// A module's crate as a dependency of the others: `m_<name>` (translate_program.sh adds the
/// dependencies a module's tc run lists in `<out>/deps`).
pub fn crate_name(stem: &str) -> String {
    stem.replace(['.', '-'], "_")
}

/// The modules whose crates module `me`'s code may call directly (cross-module guards, through
/// their `exports`): the ones it imports from, directly or through others, unless they import
/// it back, as crate dependencies must not form a cycle. Every module's tc run derives the same
/// answer from the layout.
pub fn callable(l: &Layout, me: usize) -> Vec<bool> {
    let n = l.modules.len();
    let edges: Vec<Vec<usize>> = l
        .modules
        .iter()
        .map(|m| {
            m.imports
                .iter()
                .filter_map(|(dll, _)| l.modules.iter().position(|x| x.stem == *dll))
                .collect()
        })
        .collect();
    let reach = |from: usize| {
        let mut seen = vec![false; n];
        let mut stack = vec![from];
        while let Some(i) = stack.pop() {
            for &j in &edges[i] {
                if !seen[j] {
                    seen[j] = true;
                    stack.push(j);
                }
            }
        }
        seen
    };
    let mine = reach(me);
    (0..n)
        .map(|j| j != me && mine[j] && !reach(j)[me])
        .collect()
}
