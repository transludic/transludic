//! No exit kind as a bare number in the sources that write or read a compiled function's
//! result (runtime exit_kind.rs): this crate, tc's code generator and the runtime's tcir.rs.
//!
//! The numbering changed once (a return was 4 and is 0) and may again. A branch written
//! against another numbering merges without a conflict, compiles, and then takes a return
//! for a jump: so a number where a name belongs fails here instead. What counts as one
//! (`literal_kind`):
//! - a result with its kind already in it (`ret i64 17179869184`, `0x4_0040_1000`);
//! - a small number shifted to the kind's place (`4 << 32`, `(4 as u64) << 32`);
//! - a kind compared with a number in IR text (`icmp eq i64 %kind, 4`);
//! - a result's high half compared with one in Rust (`r >> 32 == 4`, or in an assert_eq);
//! - an exit kind defined again (`const EXIT_RET: u32 = 4;`): only exit_kind.rs has numbers;
//! - a result tested for kind 0 by its size in IR text (`icmp ult i64 %res, 4294967296`):
//!   that was "go on" under the old numbering and is a return now. Told from a 4 GiB bound
//!   by the value's name only (`result_name`).
//!
//! `1 << 32` and 4294967296 are otherwise left alone, being 4 GiB everywhere else, and so is
//! a high half compared with 0 (an overflow test), and a number that is one operand of
//! arithmetic before the shift (`n * 4 << 32`). Comment lines are skipped, and so is a line
//! with the words `exit-kind-lint: ok` for a number that is right as it stands.
//!
//! Right code it refuses all the same, each of which takes that comment (none is in the tree):
//! a hex constant from 0x2_0000_0000 to 0xF_FFFF_FFFF (a 36-bit mask, an 8 GiB bound); a
//! decimal between 2^32 and 2^36 on a line with `i64` in it; a high half compared with 1 to 15
//! in ordinary 64-bit arithmetic (`if sum >> 32 == 1`); a constant of another meaning named
//! `EXIT_<something>` with a number; an IR value with `kind` in its name compared with any
//! number, 0 included (0 is EXIT_RET).
//!
//! What a scan of lines can't see: a kind compared after it was taken apart
//! (`match kind { 4 => .. }`), a number stored as a JIT region's S_KIND, a shift split over
//! two lines, a result under a name `result_name` doesn't know compared with 4 GiB, and code
//! that relied on the old kind 0 by writing no kind at all (a bare zero-extended pc meant
//! "go on" and is a return now). Against those stands only the ABI
//! number in `runtime::ir_mode_check!`, which makes such a branch's generated code refuse to
//! build, and the tests of whatever the branch added.

/// The numeric literals of `line` (decimal or 0x, `_` allowed, an integer type suffix
/// dropped): value, whether hex, the text before and the text after.
fn numbers(line: &str) -> Vec<(u128, bool, &str, &str)> {
    let b = line.as_bytes();
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        let start = i;
        // Part of a name, or the fraction of a float.
        let inside = start > 0 && (ident(b[start - 1]) || b[start - 1] == b'.');
        let hex = b[i] == b'0' && matches!(b.get(i + 1), Some(b'x' | b'X'));
        if hex {
            i += 2;
        }
        let digits = i;
        while i < b.len()
            && (b[i] == b'_'
                || if hex {
                    b[i].is_ascii_hexdigit()
                } else {
                    b[i].is_ascii_digit()
                })
        {
            i += 1;
        }
        let text: String = line[digits..i].chars().filter(|c| *c != '_').collect();
        let end = i;
        while i < b.len() && ident(b[i]) {
            i += 1;
        }
        let integer = matches!(
            &line[end..i],
            "" | "u64" | "i64" | "u32" | "i32" | "usize" | "u128"
        );
        let float = b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(u8::is_ascii_digit);
        if inside || float || !integer {
            continue;
        }
        if let Ok(v) = u128::from_str_radix(&text, if hex { 16 } else { 10 }) {
            out.push((v, hex, &line[..start], &line[i..]));
        }
    }
    out
}

/// What follows a literal once its own cast and parenthesis are passed: `4`, `4u64`,
/// `(4 as u64)` and `(4)` are the literal; in `f(x + 4)` the parenthesis is the call's, and
/// what follows it is nothing of the literal's (None).
fn after_literal<'a>(before: &str, after: &'a str) -> Option<&'a str> {
    let a = after.trim_start();
    let a = ["as u64", "as u128"]
        .iter()
        .find_map(|p| a.strip_prefix(p))
        .map_or(a, str::trim_start);
    match a.strip_prefix(')') {
        Some(rest) if before.trim_end().ends_with('(') => Some(rest.trim_start()),
        Some(_) => None,
        None => Some(a),
    }
}

/// `s` without the trailing spaces, `)` and casts between an expression and its comparison.
fn before_casts(mut s: &str) -> &str {
    loop {
        let t = s.trim_end();
        let Some(rest) = [")", "as u32", "as u64"]
            .iter()
            .find_map(|p| t.strip_suffix(p))
        else {
            return t;
        };
        s = rest;
    }
}

/// `word` with its `{...}` format arguments taken out.
fn without_args(word: &str) -> String {
    let mut depth = 0;
    word.chars()
        .filter(|c| {
            match c {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => return depth == 0,
            }
            false
        })
        .collect()
}

/// The name of the IR value `word`, format arguments taken out: `%kind`, `%{me}kind` and
/// `{me}kind` (an argument that carries the `%`) are all `kind`. None for anything else.
fn ir_name(word: &str) -> Option<String> {
    if !word.starts_with(['%', '{']) {
        return None;
    }
    Some(without_args(word).trim_start_matches('%').to_string())
}

/// Whether an IR value's name is one this code gives a compiled function's whole result:
/// `r`, or a name ending in `res`, `result` or `packed`, digits after it aside.
fn result_name(name: &str) -> bool {
    let name = name.trim_end_matches(|c: char| c.is_ascii_digit());
    name == "r"
        || ["res", "result", "packed"]
            .iter()
            .any(|s| name.ends_with(s))
}

/// What `line` does with an exit kind as a number, if anything.
fn literal_kind(line: &str) -> Option<&'static str> {
    if line.trim_start().starts_with("//") || line.contains("exit-kind-lint: ok") {
        return None;
    }
    if let Some(at) = line.find("const EXIT_")
        && let Some((_, value)) = line[at..].split_once('=')
        && value.trim_start().starts_with(|c: char| c.is_ascii_digit())
    {
        return Some("an exit kind defined outside runtime exit_kind.rs");
    }
    for (v, hex, before, after) in numbers(line) {
        // Kinds 2 to 15 in the high half (1 is 4 GiB and 64-bit code's addresses, an image
        // at 0x1_4000_0000). In decimal, in IR text or with an empty low half: other big
        // decimals are times and sizes.
        let packed = if hex {
            (2..16).contains(&(v >> 32))
        } else {
            v > 1 << 32 && v < 16 << 32 && (line.contains("i64") || v as u32 == 0)
        };
        if packed {
            return Some("a result with its kind written as a number");
        }
        // `n * 4 << 32` shifts the product: `*`, `/`, `%`, `+` and `-` bind before `<<`.
        let operand = before.trim_end().ends_with(['*', '/', '%', '+', '-']);
        if (2..16).contains(&v)
            && !operand
            && let Some(by) = after_literal(before, after).and_then(|a| a.strip_prefix("<<"))
            && let Some(rest) = by.trim_start().strip_prefix("32")
            && !rest.starts_with(|c: char| c.is_ascii_digit())
        {
            return Some("a number shifted to the kind's place");
        }
        let b = before.trim_end();
        // "Is the kind 0" as a size test of the whole result: below 4 GiB, or not.
        if (v == 1 << 32 || v == u128::from(u32::MAX))
            && !hex
            && line.contains("icmp")
            && let Some(operand) = b.strip_suffix(',')
            && let Some(word) = operand.split_whitespace().last()
            && ir_name(word).is_some_and(|n| result_name(&n))
        {
            return Some("a result tested for kind 0 by its size");
        }
        if line.contains("icmp")
            && let Some(operand) = b.strip_suffix(',')
            && let Some(word) = operand.split_whitespace().last()
            && ir_name(word).is_some_and(|n| n.contains("kind"))
        {
            return Some("a kind compared with a number in IR text");
        }
        // `x >> 32 == 4`, and `assert_eq!((x >> 32) as u32, 4)`. Not 0: an overflow test.
        let compared = b
            .strip_suffix("==")
            .or_else(|| b.strip_suffix("!="))
            .or_else(|| b.strip_suffix(',').filter(|_| line.contains("assert")));
        if (1..16).contains(&v)
            && let Some(lhs) = compared
            && let Some(shifted) = before_casts(lhs).strip_suffix("32")
            && shifted.trim_end().ends_with(">>")
        {
            return Some("a result's high half compared with a number");
        }
    }
    None
}

#[test]
fn the_scan_finds_a_literal_kind() {
    for bad in [
        // Kind 4 (the old return) with no pc, and with one.
        "  ret i64 17179869184",
        "ret i64 17179873280",
        "  %x = or i64 %z, 12884901888",
        "let r = 0x4_0000_0000 | pc;",
        "let r = 0x4_0040_1000u64;",
        "let r = 4u64 << 32 | pc;",
        "let r = (4 as u64) << 32 | u64::from(DONE);",
        "    (3 << 32) | pc",
        "  %ok = icmp eq i64 %kind, 4",
        "  {me}ok = icmp ne i32 %{me}kind, 0",
        "  {me}normal = icmp eq i64 {me}kind, 4",
        "if (r >> 32) as u32 == 4 {",
        "if r >> 32 != 4 {",
        "assert_eq!((x >> 32) as u32, 4, \"{name}\");",
        "const EXIT_RET: u32 = 4;",
        "    pub const EXIT_NEXT: u32 = 0;",
        // The old test for kind 0, by the result's size.
        "  %go = icmp ult i64 %r, 4294967296",
        "  {me}go = icmp ult i64 {me}res, 4294967296",
        "  %left = icmp uge i64 %result2, 4294967296",
        "  %go = icmp ule i64 %{t}packed, 4294967295",
    ] {
        assert!(literal_kind(bad).is_some(), "not found in: {bad}");
    }
    for good in [
        "  %ok = icmp eq i64 %kind, {EXIT_RET}",
        "            (EXIT_UNWIND as u64) << 32,",
        "let r = pack(EXIT_JUMP, pc);",
        "pub const EXIT_RET: u32 = runtime::exit_kind::EXIT_RET;",
        // Ordinary 64-bit arithmetic.
        "let v = (u64::from(read(addr + 4)) << 32) | lo;",
        "if q >> 32 != 0 {",
        "const NS: u64 = 5_000_000_000;",
        "let hi = split(x >> 32, 4);",
        // 4 GiB.
        "  %fits = icmp ule i64 %end, 4294967296",
        "if new_size <= 1 << 32 {",
        "let x = (1u64 << 32 | 5) / d as u64;",
        "let carry = (1u64 << 32) as f64;",
        "        4294967296.0,",
        "  {t}fits = icmp ult i64 {t}last, 4294967296",
        "  %fits = icmp ult i64 %r4, 65536",
        // A product shifted, not a kind.
        "let wide = n * 4 << 32;",
        "let wide = (base + 3) << 32;",
        // Another kind of kind, a 64-bit address, a format argument named kind.
        "if kind == 4 {",
        "const BASE: u64 = 0x1_4000_1000;",
        "  %{kind}_serial = icmp eq i8 %{kind}_parallel, 0",
        "  {me}is = select i1 {me}neg, i64 -4503599627370496, i64 9218868437227405312",
        "// The old numbering: ret i64 17179869184",
        "let old = 4u64 << 32; // exit-kind-lint: ok (the old number, to refuse it)",
    ] {
        assert_eq!(literal_kind(good), None, "{good}");
    }
}

#[test]
fn no_exit_kind_is_a_bare_number() {
    let here = env!("CARGO_MANIFEST_DIR");
    let mut files = vec![std::path::PathBuf::from(format!(
        "{here}/../../../runtime/src/tcir.rs"
    ))];
    for dir in [
        format!("{here}/src"),
        format!("{here}/../../../tc/src/codegen"),
    ] {
        for e in std::fs::read_dir(&dir).unwrap_or_else(|e| panic!("{dir}: {e}")) {
            let p = e.unwrap().path();
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            if name.ends_with(".rs") && name != "tests_exit_kind_lint.rs" {
                files.push(p);
            }
        }
    }
    assert!(files.len() > 100, "sources not found: {}", files.len());
    let mut bad = Vec::new();
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap();
        for (n, line) in text.lines().enumerate() {
            if let Some(what) = literal_kind(line) {
                bad.push(format!(
                    "{}:{}: {what}: {}",
                    p.display(),
                    n + 1,
                    line.trim()
                ));
            }
        }
    }
    assert!(
        bad.is_empty(),
        "exit kinds as bare numbers (use runtime::exit_kind's EXIT_* names, pack and unpack; a \
         number that is right as it stands takes the comment `exit-kind-lint: ok`):\n{}",
        bad.join("\n")
    );
}
