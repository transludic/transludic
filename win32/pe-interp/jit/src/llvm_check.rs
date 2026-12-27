//! Every call of a compiled function in a module passes the arguments its definition takes
//! (deusex-web issue 2942). LLVM accepts a call through an opaque pointer whose arguments
//! don't match, so opt and llc don't report one, and running it is undefined. `mismatches`
//! compares the text. It also names a function that is called but not in the module, a value
//! defined twice (issues 2949, 2946), a function or global that a module has twice (issue 2965)
//! and a value or label used without being defined (issue 3033), which opt reports without saying
//! what is missing.
//!
//! `module` runs it on every module that tc's back ends write, in every build: a game is
//! translated by a release build. The call strings that write `ptr %st, ptr %mem` out by hand
//! beside emit_with's `params` (deusex-web issue 2964, the audit's R1) are compared this way with
//! what their callee takes.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt;

/// `ll`, a finished tc module. Panics if `mismatches` finds something in it.
pub(crate) fn module(ll: String) -> String {
    let (bad, _) = mismatches(&[&ll]);
    let name = ll.lines().find(|line| line.starts_with("define "));
    assert!(
        bad.is_empty(),
        "a tc module that the back end wrote is wrong: {} (its first function: {})",
        bad.join("; "),
        name.unwrap_or("none")
    );
    ll
}

/// The first word of each argument in the list that starts after an opening parenthesis (up to
/// a closing parenthesis at depth 0, or the end of `text`): its type.
fn arguments(text: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let (mut depth, mut from) = (0, 0);
    let mut ended = false;
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' if depth == 0 => {
                args.push(&text[from..i]);
                ended = true;
                break;
            }
            ')' | ']' | '}' | '>' => depth -= 1,
            ',' if depth == 0 => {
                args.push(&text[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    if !ended {
        args.push(&text[from..]);
    }
    args.into_iter()
        .filter_map(|a| a.split_whitespace().next())
        .collect()
}

/// The symbol that a line of a module introduces at top level, a function or a global, and whether
/// the line defines it or only declares it.
pub(crate) fn introduced(line: &str) -> Option<(&str, bool)> {
    if let Some(global) = line.strip_prefix('@') {
        let (name, value) = global.split_once(" = ")?;
        let linkage = value.split(['"', '{', '[']).next()?.split_whitespace();
        let external = linkage
            .take_while(|word| !matches!(*word, "global" | "constant" | "alias"))
            .any(|word| matches!(word, "external" | "extern_weak"));
        return Some((name, !external));
    }
    let defines = line.starts_with("define ");
    if !defines && !line.starts_with("declare ") {
        return None;
    }
    let (name, _) = line.split_once('@')?.1.split_once('(')?;
    Some((name, defines))
}

/// What the names of compiled functions and of their helpers start with: a function and its other
/// bodies, a loop's copy of a helper and the helper of a profiled call.
const PREFIXES: [&str; 6] = ["@t_", "@tcip_", "@tcig_", "@tr_", "@tm_", "@tl_"];

/// Whether a bare symbol name (without leading `@`) is checked by `Record` and `uses`.
pub(crate) fn is_tracked(name: &str) -> bool {
    PREFIXES.iter().any(|p| name.starts_with(&p[1..]))
}

/// The LLVM argument types of a tracked function definition, declaration, or call.
/// `Static` avoids heap allocation for `Row::param_types` (derived from the same table as
/// `Row::list`); `Dynamic` parses the actual formatted argument list written to IR while interning
/// common scalar types to avoid per-argument String allocations.
#[derive(Clone, Eq)]
pub(crate) enum ArgTypes {
    Static(&'static [&'static str]),
    Dynamic(Vec<Cow<'static, str>>),
}

fn intern_type(t: &str) -> Cow<'static, str> {
    match t {
        "ptr" => Cow::Borrowed("ptr"),
        "i32" => Cow::Borrowed("i32"),
        "i64" => Cow::Borrowed("i64"),
        "i16" => Cow::Borrowed("i16"),
        "i8" => Cow::Borrowed("i8"),
        "i1" => Cow::Borrowed("i1"),
        "double" => Cow::Borrowed("double"),
        "float" => Cow::Borrowed("float"),
        other => Cow::Owned(other.to_string()),
    }
}

impl ArgTypes {
    pub(crate) fn len(&self) -> usize {
        match self {
            Self::Static(s) => s.len(),
            Self::Dynamic(v) => v.len(),
        }
    }

    pub(crate) fn from_args_text(args: &str) -> Self {
        Self::Dynamic(arguments(args).into_iter().map(intern_type).collect())
    }

    fn as_strs(&self) -> impl Iterator<Item = &str> {
        enum Iter<'a> {
            Static(std::slice::Iter<'a, &'static str>),
            Dynamic(std::slice::Iter<'a, Cow<'static, str>>),
        }
        impl<'a> Iterator for Iter<'a> {
            type Item = &'a str;
            fn next(&mut self) -> Option<&'a str> {
                match self {
                    Self::Static(it) => it.next().copied(),
                    Self::Dynamic(it) => it.next().map(Cow::as_ref),
                }
            }
        }
        match self {
            Self::Static(s) => Iter::Static(s.iter()),
            Self::Dynamic(v) => Iter::Dynamic(v.iter()),
        }
    }
}

impl PartialEq for ArgTypes {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.as_strs().eq(other.as_strs())
    }
}

impl fmt::Debug for ArgTypes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.as_strs()).finish()
    }
}

/// Per-`emit_with` staging buffer for tracked calls, handed PCs, and narrow entry PCs.
/// Dropped cleanly on `bad_depth` retry or a discarded TSO split probe, and committed into
/// the module's `Record` only once the emitted function is kept.
#[derive(Default)]
pub(crate) struct FnRecord {
    pub(crate) calls: Vec<(String, ArgTypes)>,
    pub(crate) handed: Vec<u32>,
    pub(crate) narrow_used: Vec<u32>,
}

impl FnRecord {
    pub(crate) fn call(&mut self, callee: &str, args: ArgTypes) {
        let name = callee.strip_prefix('@').unwrap_or(callee);
        if is_tracked(name) {
            self.calls.push((name.to_string(), args));
        }
    }

    pub(crate) fn call_static(&mut self, callee: &str, args: &'static [&'static str]) {
        self.call(callee, ArgTypes::Static(args));
    }

    pub(crate) fn call_from_args(&mut self, callee: &str, args_text: &str) {
        let name = callee.strip_prefix('@').unwrap_or(callee);
        if is_tracked(name) {
            self.calls
                .push((name.to_string(), ArgTypes::from_args_text(args_text)));
        }
    }

    pub(crate) fn hand(&mut self, pc: u32) {
        self.handed.push(pc);
    }

    pub(crate) fn hand_str(&mut self, s: &str) {
        if let Some(pc) = super::entries::parse_const_pc(s) {
            self.handed.push(pc);
        }
    }

    pub(crate) fn narrow(&mut self, pc: u32) {
        self.narrow_used.push(pc);
    }

    pub(crate) fn narrow_str(&mut self, s: &str) {
        if let Some(pc) = super::entries::parse_const_pc(s) {
            self.narrow_used.push(pc);
        }
    }

    pub(crate) fn extend(&mut self, other: FnRecord) {
        self.calls.extend(other.calls);
        self.handed.extend(other.handed);
        self.narrow_used.extend(other.narrow_used);
    }

    pub(crate) fn calls_name(&self, name: &str) -> bool {
        self.calls.iter().any(|(n, _)| n == name)
    }
}

const DEF_PARAM: u8 = 1 << 0;
const DEF_VALUE: u8 = 1 << 1;
const DEF_LABEL: u8 = 1 << 2;
const USED: u8 = 1 << 3;
const DEF_ANY: u8 = DEF_PARAM | DEF_VALUE | DEF_LABEL;

#[derive(Clone, Copy, Default)]
struct Slot {
    epoch: u32,
    hash: u64,
    start: u32,
    len: u32,
    flags: u8,
}

/// Reused open-addressed table for single-function SSA duplicate-def and undefined-use checks.
/// Zero `unsafe`, zero per-function heap allocation after warm-up (epoch counter reset).
struct SsaTable {
    slots: Vec<Slot>,
    used: Vec<u32>,
    count: usize,
    epoch: u32,
}

impl SsaTable {
    fn new() -> Self {
        Self {
            slots: vec![Slot::default(); 256],
            used: Vec::with_capacity(128),
            count: 0,
            epoch: 1,
        }
    }

    fn reset(&mut self) {
        self.used.clear();
        self.count = 0;
        self.epoch = self.epoch.wrapping_add(1);
        if self.epoch == 0 {
            for s in &mut self.slots {
                s.epoch = 0;
            }
            self.epoch = 1;
        }
    }

    #[inline]
    fn hash_bytes(b: &[u8]) -> u64 {
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        for &x in b {
            h ^= u64::from(x);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    fn grow(&mut self) {
        let new_len = self.slots.len() * 2;
        let mask = new_len - 1;
        let mut next = vec![Slot::default(); new_len];
        self.used.clear();
        let epoch = self.epoch;
        for s in &self.slots {
            if s.epoch != epoch {
                continue;
            }
            let mut idx = (s.hash as usize) & mask;
            while next[idx].epoch == epoch {
                idx = (idx + 1) & mask;
            }
            next[idx] = *s;
            if s.flags & USED != 0 {
                self.used.push(idx as u32);
            }
        }
        self.slots = next;
    }

    /// Insert or update `buf[start..start + len]` with `flag`; returns the previous flag bits.
    #[inline]
    fn insert(&mut self, buf: &[u8], start: usize, len: usize, flag: u8) -> u8 {
        if (self.count + 1) * 2 >= self.slots.len() {
            self.grow();
        }
        let key = &buf[start..start + len];
        let hash = Self::hash_bytes(key);
        let mask = self.slots.len() - 1;
        let epoch = self.epoch;
        let mut idx = (hash as usize) & mask;
        loop {
            let slot = &mut self.slots[idx];
            if slot.epoch != epoch {
                *slot = Slot {
                    epoch,
                    hash,
                    start: start as u32,
                    len: len as u32,
                    flags: flag,
                };
                self.count += 1;
                if flag & USED != 0 {
                    self.used.push(idx as u32);
                }
                return 0;
            }
            if slot.hash == hash
                && slot.len as usize == len
                && &buf[slot.start as usize..slot.start as usize + len] == key
            {
                let prev = slot.flags;
                slot.flags |= flag;
                if prev & USED == 0 && flag & USED != 0 {
                    self.used.push(idx as u32);
                }
                return prev;
            }
            idx = (idx + 1) & mask;
        }
    }
}

#[inline]
fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'.'
}

/// Find the byte offset of `" = "` in `s`, if present.
#[inline]
fn find_assign(s: &[u8]) -> Option<usize> {
    if s.len() < 3 {
        return None;
    }
    let mut i = 0;
    let end = s.len() - 2;
    while i < end {
        if s[i] == b' ' && s[i + 1] == b'=' && s[i + 2] == b' ' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Scan all `%ident` tokens in `buf[from..to]` outside double-quoted strings and mark `flag`.
fn scan_percent_names(table: &mut SsaTable, buf: &[u8], from: usize, to: usize, flag: u8) {
    let mut i = from;
    let mut in_quotes = false;
    while i < to {
        let b = buf[i];
        if b == b'"' {
            in_quotes = !in_quotes;
            i += 1;
            continue;
        }
        if !in_quotes && b == b'%' {
            let start = i + 1;
            let mut end = start;
            while end < to && is_ident_byte(buf[end]) {
                end += 1;
            }
            table.insert(buf, start, end - start, flag);
            i = end;
            continue;
        }
        i += 1;
    }
}

/// Module-level verification record populated during IR emission, replacing the post-hoc text
/// scans of `mismatches(&[&ll])` in all builds (debug and release).
pub(crate) struct Record {
    /// Every function name defined in this module (tracked or not), for `body::declarations`.
    pub(crate) defined_all: HashSet<String>,
    first_define: Option<String>,
    signatures: HashMap<String, ArgTypes>,
    again: BTreeSet<String>,
    calls: Vec<(String, ArgTypes)>,
    ssa_errors: Vec<String>,
    table: SsaTable,
    #[cfg(test)]
    recorded_defines: Vec<(String, ArgTypes)>,
    #[cfg(test)]
    recorded_declares: Vec<(String, ArgTypes)>,
}

impl Record {
    pub(crate) fn new() -> Self {
        Self {
            defined_all: HashSet::new(),
            first_define: None,
            signatures: HashMap::new(),
            again: BTreeSet::new(),
            calls: Vec::new(),
            ssa_errors: Vec::new(),
            table: SsaTable::new(),
            #[cfg(test)]
            recorded_defines: Vec::new(),
            #[cfg(test)]
            recorded_declares: Vec::new(),
        }
    }

    pub(crate) fn define(&mut self, name: &str, args: ArgTypes) {
        self.defined_all.insert(name.to_string());
        if is_tracked(name) {
            #[cfg(test)]
            self.recorded_defines.push((name.to_string(), args.clone()));
            if self.signatures.insert(name.to_string(), args).is_some() {
                self.again.insert(name.to_string());
            }
        }
    }

    pub(crate) fn declare_line(&mut self, line: &str) {
        let Some(rest) = line.strip_prefix("declare ") else {
            return;
        };
        let Some(at) = rest.find('@') else {
            return;
        };
        let after = &rest[at + 1..];
        let len = after
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .unwrap_or(after.len());
        let name = &after[..len];
        if !is_tracked(name) {
            return;
        }
        let Some(list) = after[len..].strip_prefix('(') else {
            return;
        };
        let args = ArgTypes::from_args_text(list);
        #[cfg(test)]
        self.recorded_declares
            .push((name.to_string(), args.clone()));
        if self.signatures.insert(name.to_string(), args).is_some() {
            self.again.insert(name.to_string());
        }
    }

    pub(crate) fn call(&mut self, callee: &str, args: ArgTypes) {
        let name = callee.strip_prefix('@').unwrap_or(callee);
        if is_tracked(name) {
            self.calls.push((name.to_string(), args));
        }
    }

    pub(crate) fn call_static(&mut self, callee: &str, args: &'static [&'static str]) {
        self.call(callee, ArgTypes::Static(args));
    }

    pub(crate) fn call_from_args(&mut self, callee: &str, args_text: &str) {
        let name = callee.strip_prefix('@').unwrap_or(callee);
        if is_tracked(name) {
            self.calls
                .push((name.to_string(), ArgTypes::from_args_text(args_text)));
        }
    }

    /// Commit a kept function's staged `FnRecord` into the module record, `handed` PCs, and
    /// (when `narrow` is active for this function) `narrow.used`.
    pub(super) fn commit(
        &mut self,
        fn_rec: FnRecord,
        handed: &mut BTreeSet<u32>,
        narrow: Option<&super::entries::Narrow<'_>>,
    ) {
        self.calls.extend(fn_rec.calls);
        handed.extend(fn_rec.handed);
        if let Some(n) = narrow
            && !fn_rec.narrow_used.is_empty()
        {
            n.used.borrow_mut().extend(fn_rec.narrow_used);
        }
    }

    /// Single byte-level pass over one or more emitted `define ... { ... }` functions in `slice`:
    /// records every `define` signature, checks duplicate label/value definitions across all
    /// functions, and checks undefined `%` uses in tracked (`PREFIXES`) functions.
    pub(crate) fn check_functions(&mut self, slice: &str) {
        let bytes = slice.as_bytes();
        let len = bytes.len();
        let mut pos = 0;
        let mut in_fn: Option<(&str, bool)> = None;

        while pos < len {
            let line_start = pos;
            while pos < len && bytes[pos] != b'\n' {
                pos += 1;
            }
            let mut line_end = pos;
            if pos < len {
                pos += 1; // skip '\n'
            }
            if line_end > line_start && bytes[line_end - 1] == b'\r' {
                line_end -= 1;
            }
            let line = &slice[line_start..line_end];

            if let Some((at_name, is_tracked)) = in_fn {
                if line == "}" {
                    if is_tracked {
                        self.flush_undefined(slice, at_name);
                    }
                    in_fn = None;
                    continue;
                }
                let line_bytes = &bytes[line_start..line_end];
                // Skip leading whitespace (matches `str::trim_start`).
                let mut trim_off = 0;
                while trim_off < line_bytes.len() && line_bytes[trim_off].is_ascii_whitespace() {
                    trim_off += 1;
                }
                let trimmed_start = line_start + trim_off;
                let trimmed = &bytes[trimmed_start..line_end];

                if !line_bytes.is_empty() && line_bytes[line_bytes.len() - 1] == b':' {
                    if trim_off == 0 {
                        let label_len = line_bytes.len() - 1;
                        let prev = self.table.insert(bytes, line_start, label_len, DEF_LABEL);
                        if prev & DEF_LABEL != 0 {
                            self.ssa_errors.push(format!(
                                "a function defines {} twice",
                                &slice[line_start..line_start + label_len]
                            ));
                        }
                    } else if is_tracked {
                        let label_len = trimmed.len() - 1;
                        self.table
                            .insert(bytes, trimmed_start, label_len, DEF_LABEL);
                    }
                    continue;
                }

                if trimmed.first() == Some(&b'%')
                    && let Some(eq_off) = find_assign(trimmed)
                {
                    let lhs_start = trimmed_start + 1;
                    let lhs_len = eq_off - 1;
                    let prev = self.table.insert(bytes, lhs_start, lhs_len, DEF_VALUE);
                    if prev & DEF_VALUE != 0 {
                        self.ssa_errors.push(format!(
                            "a function defines {} twice",
                            &slice[trimmed_start..trimmed_start + eq_off]
                        ));
                    }
                    if is_tracked {
                        scan_percent_names(
                            &mut self.table,
                            bytes,
                            trimmed_start + eq_off + 3,
                            line_end,
                            USED,
                        );
                    }
                    continue;
                }

                if is_tracked {
                    scan_percent_names(&mut self.table, bytes, trimmed_start, line_end, USED);
                }
            } else if line.starts_with("define ") {
                if self.first_define.is_none() {
                    self.first_define = Some(line.to_string());
                }
                let at_name = line
                    .find('@')
                    .map(|at| {
                        let rest = &line[at..];
                        rest.split('(').next().unwrap_or(rest)
                    })
                    .unwrap_or("");
                let bare = at_name.strip_prefix('@').unwrap_or("");
                let tracked = PREFIXES.iter().any(|p| at_name.starts_with(p));
                if !bare.is_empty() {
                    self.defined_all.insert(bare.to_string());
                    if tracked
                        && let Some(at) = line.find('@')
                        && let Some(list) = line[at + 1 + bare.len()..].strip_prefix('(')
                    {
                        let args = ArgTypes::from_args_text(list);
                        #[cfg(test)]
                        self.recorded_defines.push((bare.to_string(), args.clone()));
                        if self.signatures.insert(bare.to_string(), args).is_some() {
                            self.again.insert(bare.to_string());
                        }
                    }
                }
                self.table.reset();
                if tracked {
                    scan_percent_names(&mut self.table, bytes, line_start, line_end, DEF_PARAM);
                }
                in_fn = Some((at_name, tracked));
            }
        }

        if let Some((at_name, true)) = in_fn {
            self.flush_undefined(slice, at_name);
        }
    }

    fn flush_undefined(&mut self, slice: &str, at_name: &str) {
        let mut missing: Vec<&str> = Vec::new();
        for &idx in &self.table.used {
            let slot = &self.table.slots[idx as usize];
            if slot.flags & DEF_ANY == 0 {
                let s = slot.start as usize;
                missing.push(&slice[s..s + slot.len as usize]);
            }
        }
        if !missing.is_empty() {
            missing.sort_unstable();
            for value in missing {
                self.ssa_errors.push(format!(
                    "{at_name} uses %{value}, which it neither defines nor takes"
                ));
            }
        }
    }

    pub(crate) fn errors(&self) -> Vec<String> {
        let mut bad = self.ssa_errors.clone();
        for name in &self.again {
            bad.push(format!("a module defines or declares @{name} twice"));
        }
        for (name, args) in &self.calls {
            if self.again.contains(name) {
                continue;
            }
            match self.signatures.get(name) {
                None => bad.push(format!(
                    "a call of @{name}, which its module neither defines nor declares"
                )),
                Some(want) if want != args => bad.push(format!(
                    "a call of @{name} has {} arguments {args:?}, the function takes {} {want:?}",
                    args.len(),
                    want.len()
                )),
                Some(_) => {}
            }
        }
        bad
    }

    /// Panics with the exact `check::module` format if any recorded check failed.
    /// Runs in all builds, including release.
    pub(crate) fn verify(&self) {
        let bad = self.errors();
        assert!(
            bad.is_empty(),
            "a tc module that the back end wrote is wrong: {} (its first function: {})",
            bad.join("; "),
            self.first_define.as_deref().unwrap_or("none")
        );
    }

    /// Cross-check the emission-time record against the text-scanning oracle (`uses`,
    /// `defined_twice`, `undefined`, `mismatches`).
    #[cfg(test)]
    pub(crate) fn verify_against_text(&self, ll: &str) {
        let text_uses = uses(ll);
        let to_sorted = |v: Vec<(String, Vec<String>)>| {
            let mut v = v;
            v.sort();
            v
        };
        let from_rec = |v: &[(String, ArgTypes)]| {
            to_sorted(
                v.iter()
                    .map(|(n, a)| (n.clone(), a.as_strs().map(str::to_string).collect()))
                    .collect(),
            )
        };
        let from_text = |kind: &str| {
            to_sorted(
                text_uses
                    .iter()
                    .filter(|(k, ..)| *k == kind)
                    .map(|(_, n, a)| {
                        (
                            (*n).to_string(),
                            a.iter().map(|s| (*s).to_string()).collect(),
                        )
                    })
                    .collect(),
            )
        };
        assert_eq!(
            from_rec(&self.recorded_defines),
            from_text("define"),
            "recorded defines differ from text oracle"
        );
        assert_eq!(
            from_rec(&self.recorded_declares),
            from_text("declare"),
            "recorded declares differ from text oracle"
        );
        assert_eq!(
            from_rec(&self.calls),
            from_text("call"),
            "recorded calls differ from text oracle"
        );
        let mut oracle_ssa: Vec<String> = defined_twice(ll)
            .into_iter()
            .map(|n| format!("a function defines {n} twice"))
            .chain(undefined(ll))
            .collect();
        oracle_ssa.sort();
        let mut rec_ssa = self.ssa_errors.clone();
        rec_ssa.sort();
        assert_eq!(
            rec_ssa, oracle_ssa,
            "recorded SSA errors differ from text oracle"
        );
        let mut oracle_all = mismatches(&[ll]).0;
        oracle_all.sort();
        let mut rec_all = self.errors();
        rec_all.sort();
        assert_eq!(
            rec_all, oracle_all,
            "recorded module errors differ from text oracle"
        );
    }
}

/// Each use of a name that starts with one of `PREFIXES`: the word before it that says what it is
/// (define, declare or call), the name and the arguments' types. A line that defines or declares
/// a function has that one name.
fn uses(module: &str) -> Vec<(&str, &str, Vec<&str>)> {
    let mut found = Vec::new();
    let mut at = 0;
    for line in module.split_inclusive('\n') {
        let start = at;
        at += line.len();
        let word = line.split_whitespace().next().unwrap_or_default();
        if word.starts_with(';') {
            continue;
        }
        let kind = match word {
            "define" | "declare" => word,
            _ => "call",
        };
        let mut names: Vec<usize> = PREFIXES
            .iter()
            .flat_map(|prefix| line.match_indices(prefix))
            .map(|(i, _)| i)
            .collect();
        names.sort();
        if kind != "call" {
            names.truncate(1);
        }
        for i in names {
            let name = &module[start + i + 1..];
            let len = name
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                .unwrap_or(name.len());
            if let Some(list) = name[len..].strip_prefix('(') {
                found.push((kind, &name[..len], arguments(list)));
            }
        }
    }
    found
}

/// The values and labels that a function of the module defines more than once: opt refuses it.
pub(crate) fn defined_twice(ll: &str) -> Vec<&str> {
    let mut twice = Vec::new();
    for function in ll.split("\ndefine ").skip(1) {
        let mut seen = BTreeSet::new();
        for line in function.lines().take_while(|line| *line != "}") {
            let value = line.trim_start().split_once(" = ").map(|(name, _)| name);
            let name = value.filter(|name| name.starts_with('%'));
            let name = name.or_else(|| line.strip_suffix(':'));
            twice.extend(name.filter(|name| !seen.insert(*name)));
        }
    }
    twice
}

/// The `%` names in a line of a function, outside its quoted text (an inline asm's).
fn names(line: &str) -> impl Iterator<Item = &str> {
    let code = line.split('"').step_by(2);
    code.flat_map(|text| text.split('%').skip(1)).map(|rest| {
        let end = rest.find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'));
        &rest[..end.unwrap_or(rest.len())]
    })
}

/// The values and labels that a function named with one of `PREFIXES` uses and neither defines
/// nor takes as a parameter, each with its function. opt: "use of undefined value".
pub(crate) fn undefined(ll: &str) -> Vec<String> {
    let mut bad = Vec::new();
    let first = ll.strip_prefix("define ");
    for function in first.into_iter().chain(ll.split("\ndefine ").skip(1)) {
        let mut lines = function.lines().take_while(|line| *line != "}");
        let head = lines.next().unwrap_or_default();
        let name = head.find('@').map_or("", |at| &head[at..]);
        if !PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
            continue;
        }
        let name = name.split('(').next().unwrap_or_default();
        let mut defined: BTreeSet<&str> = names(head).collect();
        let mut used = BTreeSet::new();
        for line in lines.map(str::trim_start) {
            if let Some(label) = line.strip_suffix(':') {
                defined.insert(label);
                continue;
            }
            let mut names = names(line);
            if line.starts_with('%') && line.contains(" = ") {
                defined.extend(names.next());
            }
            used.extend(names);
        }
        let missing = used.difference(&defined);
        bad.extend(
            missing
                .map(|value| format!("{name} uses %{value}, which it neither defines nor takes")),
        );
    }
    bad
}

/// The calls whose arguments aren't the ones their function takes, in count or in type, or whose
/// function the module doesn't have, the declarations that differ from another module's
/// definition, the functions and globals a module defines or declares more than once (a function's
/// calls aren't compared then), the values defined twice and the values used but not defined; and
/// how many calls were compared.
pub(crate) fn mismatches(modules: &[&str]) -> (Vec<String>, usize) {
    let (mut bad, mut calls) = (Vec::new(), 0);
    let mut own = Vec::new();
    // The definitions another module can link to.
    let mut public = HashMap::new();
    for text in modules {
        let twice = defined_twice(text).into_iter();
        bad.extend(twice.map(|name| format!("a function defines {name} twice")));
        bad.extend(undefined(text));
        let uses = uses(text);
        let mut signatures = HashMap::new();
        let mut again = BTreeSet::new();
        for (_, name, args) in uses.iter().filter(|(kind, ..)| *kind != "call") {
            if signatures.insert(*name, args.clone()).is_some() {
                again.insert(*name);
            }
        }
        let internal = |name: &str| {
            let it = format!(" @{name}(");
            (text.lines()).any(|line| line.starts_with("define internal ") && line.contains(&it))
        };
        for (kind, name, args) in &uses {
            if *kind == "define" && !internal(name) {
                public.insert(*name, args.clone());
            }
        }
        // opt: "invalid redefinition of function", "redefinition of global".
        let mut seen = BTreeSet::new();
        let twice: BTreeSet<&str> = (text.lines())
            .filter_map(introduced)
            .filter_map(|(name, _)| (!seen.insert(name)).then_some(name))
            .collect();
        let twice = twice.into_iter();
        bad.extend(twice.map(|name| format!("a module defines or declares @{name} twice")));
        own.push((uses, signatures, again));
    }
    for (uses, signatures, again) in &own {
        for (kind, name, args) in uses {
            if again.contains(name) {
                continue;
            }
            let want = match *kind {
                "call" => signatures.get(name),
                "declare" => public.get(name),
                _ => None,
            };
            if *kind == "call" && want.is_none() {
                bad.push(format!(
                    "a call of @{name}, which its module neither defines nor declares"
                ));
            }
            calls += usize::from(*kind == "call" && want.is_some());
            if let Some(want) = want
                && want != args
            {
                bad.push(format!(
                    "a {kind} of @{name} has {} arguments {args:?}, the function takes {} {want:?}",
                    args.len(),
                    want.len()
                ));
            }
        }
    }
    (bad, calls)
}

/// `module` itself, in a release build too: a module passes through unchanged, and one whose
/// call leaves an argument out is refused with the call named.
#[cfg(test)]
mod tests {
    const GOOD: &str = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {
  %r = tail call i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in)
  ret i64 %r
}
";

    #[test]
    fn a_good_module_passes() {
        assert_eq!(super::module(GOOD.to_string()), GOOD);
    }

    #[test]
    #[should_panic(
        expected = "a tc module that the back end wrote is wrong: a call of @t_1000 has 2 arguments"
    )]
    fn a_bad_module_is_refused() {
        super::module(GOOD.replace(
            "(ptr %st, ptr %mem, i32 %pc_in)\n",
            "(ptr %st, i32 %pc_in)\n",
        ));
    }

    /// A helper that uses a value of its caller (deusex-web issue 3033) is refused with the helper
    /// and the value named.
    const HELPER: &str = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {
b0:
  %xmmb = getelementptr inbounds i8, ptr %st, i64 128
  %b0_v1v = load <4 x i32>, ptr %mem, align 1
  %b0_v1 = extractelement <4 x i32> %b0_v1v, i32 0
  br label %b0_slow
b0_slow:
  %r = call i64 @t_1000_resume(ptr %st, ptr %xmmb, i32 %b0_v1)
  ret i64 %r
}
define internal i64 @t_1000_resume(ptr %st, ptr %xmmb, i32 %b0_v1) noinline cold {
entry:
  %b0_s1 = getelementptr inbounds i8, ptr %xmmb, i64 16
  store <4 x i32> %b0_v1v, ptr %b0_s1, align 4
  ret i64 0
}
";

    #[test]
    #[should_panic(
        expected = "wrong: @t_1000_resume uses %b0_v1v, which it neither defines nor takes ("
    )]
    fn an_undefined_value_is_refused() {
        super::module(HELPER.to_string());
    }

    /// What counts as defined: parameters, results, labels (a phi may name a later one) and
    /// nothing inside an inline asm's text.
    #[test]
    fn defined_values_pass() {
        let ll = HELPER
            .replace("<4 x i32> %b0_v1v, ptr %b0_s1", "i32 %b0_v1, ptr %b0_s1")
            .replace(
                "  br label %b0_slow",
                "  %b0.r = call i32 asm \"addl %eax, $0\", \"=r,0\"(i32 %b0_v1)
  br i1 false, label %b0_slow, label %b0_fast
b0_fast:
  %b0_join = phi i32 [ %b0.r, %b0 ], [ %b0_late, %b0_fast ]
  %b0_late = add i32 %b0_join, 1
  br label %b0_fast",
            );
        assert_eq!(super::undefined(&ll), Vec::<String>::new());
        assert_eq!(super::module(ll.clone()), ll);
    }

    #[test]
    fn record_checks_good_module_and_matches_oracle() {
        let mut rec = super::Record::new();
        rec.check_functions(GOOD);
        rec.call_static("@t_1000", &["ptr", "ptr", "i32"]);
        rec.verify();
        rec.verify_against_text(GOOD);
    }

    #[test]
    #[should_panic(expected = "recorded calls differ from text oracle")]
    fn record_cross_check_catches_omitted_call() {
        let mut rec = super::Record::new();
        rec.check_functions(GOOD);
        // Intentionally omit recording the call to @t_1000.
        rec.verify_against_text(GOOD);
    }

    #[test]
    #[should_panic(
        expected = "a tc module that the back end wrote is wrong: a call of @t_1000 has 2 arguments"
    )]
    fn record_verify_refuses_bad_call_arity() {
        let mut rec = super::Record::new();
        rec.check_functions(GOOD);
        rec.call_static("@t_1000", &["ptr", "i32"]);
        rec.verify();
    }

    #[test]
    #[should_panic(
        expected = "wrong: @t_1000_resume uses %b0_v1v, which it neither defines nor takes ("
    )]
    fn record_verify_refuses_undefined_value() {
        let mut rec = super::Record::new();
        rec.check_functions(HELPER);
        rec.call_static("@t_1000_resume", &["ptr", "ptr", "i32"]);
        rec.verify();
    }

    #[test]
    fn record_handles_guarded_return_two_functions_and_table_growth() {
        let mut ll = String::from(
            "define dso_local i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\n  %r = tail call i64 @t_1000_ret(ptr %st, ptr %mem, i32 %pc_in, i64 -1)\n  ret i64 %r\n}\ndefine dso_local i64 @t_1000_ret(ptr %st, ptr %mem, i32 %pc_in, i64 %dead_return) {\nentry:\n",
        );
        // Define > 300 SSA values to force SsaTable growth and rehashing mid-function.
        for i in 0..320 {
            ll.push_str(&format!("  %v{i} = add i32 %pc_in, {i}\n"));
        }
        ll.push_str("  %last = add i32 %v319, 1\n  %z = zext i32 %last to i64\n  ret i64 %z\n}\n");
        let mut rec = super::Record::new();
        rec.check_functions(&ll);
        rec.call_static("@t_1000_ret", &["ptr", "ptr", "i32", "i64"]);
        rec.verify();
        rec.verify_against_text(&ll);
    }

    #[test]
    #[should_panic(expected = "a function defines %a twice")]
    fn record_refuses_duplicate_value() {
        let ll = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\nentry:\n  %a = add i32 %pc_in, 1\n  %a = add i32 %pc_in, 2\n  ret i64 0\n}\n";
        let mut rec = super::Record::new();
        rec.check_functions(ll);
        rec.verify();
    }

    #[test]
    #[should_panic(expected = "a function defines dup twice")]
    fn record_refuses_duplicate_label() {
        let ll = "define i64 @t_1000(ptr %st, ptr %mem, i32 %pc_in) {\ndup:\n  br label %dup\ndup:\n  ret i64 0\n}\n";
        let mut rec = super::Record::new();
        rec.check_functions(ll);
        rec.verify();
    }

    #[test]
    #[should_panic(expected = "a module defines or declares @t_1000 twice")]
    fn record_refuses_duplicate_define_or_declare() {
        let mut rec = super::Record::new();
        rec.check_functions(GOOD);
        rec.declare_line("declare i64 @t_1000(ptr, ptr, i32)");
        rec.verify();
    }
}
