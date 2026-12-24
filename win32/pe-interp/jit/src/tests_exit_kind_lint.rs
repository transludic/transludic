//! No exit kind as a bare number in the sources that write or read a compiled function's
//! result (runtime exit_kind.rs): this crate, tc's code generator and the runtime's tcir.rs.
//!
//! The numbering changed once (a return was 4 and is 0) and may again. A branch written
//! against another numbering merges without a conflict, compiles, and then takes a return
//! for a jump: so a number where a name belongs fails here instead. What counts as one
//! (`literal_kind`): a result with its kind already in it (`ret i64 17179869184`), a small
//! number shifted to the kind's place (`4 << 32`), and a kind compared with a number, in IR
//! text (`icmp eq i64 %kind, 4`) or in Rust (`r >> 32 == 4`). `1 << 32` and 4294967296 are
//! left alone, being 4 GiB everywhere else. Comment lines are skipped, and so is a line with
//! the words `exit-kind-lint: ok` for a number that is right as it stands.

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

/// `s` without the leading spaces, `)` and `as u64` casts between a number and its operator.
fn after_casts(mut s: &str) -> &str {
    loop {
        let t = s.trim_start();
        let Some(rest) = [")", "as u64", "as u128"]
            .iter()
            .find_map(|p| t.strip_prefix(p))
        else {
            return t;
        };
        s = rest;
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

/// What `line` does with an exit kind as a number, if anything.
fn literal_kind(line: &str) -> Option<&'static str> {
    if line.trim_start().starts_with("//") || line.contains("exit-kind-lint: ok") {
        return None;
    }
    const KINDS: std::ops::RangeInclusive<u128> = 2..=15;
    for (v, hex, before, after) in numbers(line) {
        // More than 4 GiB and under 16 << 32. In hex only with an empty low half: 64-bit
        // code's addresses (an image at 0x1_4000_0000) are in the same range.
        if v > 1 << 32 && v < 16 << 32 && (!hex || v as u32 == 0) {
            return Some("a result with its kind written as a number");
        }
        if KINDS.contains(&v)
            && let Some(by) = after_casts(after).strip_prefix("<<")
            && let Some(rest) = by.trim_start().strip_prefix("32")
            && !rest.starts_with(|c: char| c.is_ascii_digit())
        {
            return Some("a number shifted to the kind's place");
        }
        let b = before.trim_end();
        if line.contains("icmp")
            && let Some(operand) = b.strip_suffix(',')
            && let Some(word) = operand.split_whitespace().last()
            && without_args(word).starts_with('%')
            && without_args(word).contains("kind")
        {
            return Some("a kind compared with a number in IR text");
        }
        if let Some(lhs) = b.strip_suffix("==").or_else(|| b.strip_suffix("!="))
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
        "let r = 4u64 << 32 | pc;",
        "let r = (4 as u64) << 32 | u64::from(DONE);",
        "    (3 << 32) | pc",
        "  %ok = icmp eq i64 %kind, 4",
        "  {me}ok = icmp ne i32 %{me}kind, 0",
        "if (r >> 32) as u32 == 4 {",
        "if r >> 32 != 0 {",
    ] {
        assert!(literal_kind(bad).is_some(), "not found in: {bad}");
    }
    for good in [
        "  %ok = icmp eq i64 %kind, {EXIT_RET}",
        "            (EXIT_UNWIND as u64) << 32,",
        "let r = pack(EXIT_JUMP, pc);",
        // 4 GiB.
        "  %fits = icmp ule i64 %end, 4294967296",
        "if new_size <= 1 << 32 {",
        "let x = (1u64 << 32 | 5) / d as u64;",
        "let carry = (1u64 << 32) as f64;",
        "        4294967296.0,",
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
