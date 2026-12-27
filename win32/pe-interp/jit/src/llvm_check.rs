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

use std::collections::{BTreeSet, HashMap};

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

/// The first word of each argument in the list that starts after an opening parenthesis: its type.
fn arguments(text: &str) -> Vec<&str> {
    let mut args = Vec::new();
    let (mut depth, mut from) = (0, 0);
    for (i, c) in text.char_indices() {
        match c {
            '(' | '[' | '{' | '<' => depth += 1,
            ')' if depth == 0 => {
                args.push(&text[from..i]);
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
}
