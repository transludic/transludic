// winapi's builtin scanner (EXPORT_KINDS, EXPORT_POPS, BUILTIN_TABLE), `include!`d by win32/winapi/build.rs over
// the core's src and by win32/winapi_facade/build.rs over every winapi crate's (deusex-web
// traces/winsplit/DESIGN.md). The including file imports std::path::{Path, PathBuf}.

/// OUT_DIR/export_kinds.rs: `EXPORT_KINDS`, every builtin of winapi as "dll::func" (as
/// tools/winapi_have.py names them: the top-level file or directory under src/, then the
/// function, with a COM interface's methods, in a top-level `pub mod <Interface> {` of their
/// file, as "dll::Interface::Method"), with what its body is: the `<func>_STUB` constant
/// `#[win32_derive::dllexport]` emits beside the function (win32-derive's stub_kind), so the
/// macro classifies and this only enumerates. A path this gets wrong fails winapi's build.
/// Hand-written builtins (`pub fn <func>_stdcall(ctx: &mut Context) -> Cont`) count as
/// implemented. Sorted by name.
fn export_kinds(srcs: &[PathBuf], more: &[Row]) {
    let (out, table) = export_tables(srcs, more);
    let path = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("export_kinds.rs");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(out.as_str()) {
        std::fs::write(&path, out).unwrap();
    }
    let path = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("builtin_table.rs");
    if std::fs::read_to_string(&path).ok().as_deref() != Some(table.as_str()) {
        std::fs::write(&path, table).unwrap();
    }
}

/// A builtin that no source text shows: its name in the tables, and its functions' paths in the
/// crate that includes the tables. Implemented; the bytes it pops: not known; it takes the arguments
/// of 64-bit programs whole.
#[derive(Clone)]
struct Row {
    key: String,
    entry32: String,
    entry64: String,
}

/// export_kinds's two files (export_kinds.rs, builtin_table.rs) over `srcs` and `more`, as text: the
/// keys of every root merged and sorted, a key defined under two roots a panic.
fn export_tables(srcs: &[PathBuf], more: &[Row]) -> (String, String) {
    let mut entries: Vec<(String, String, String)> = Vec::new();
    // The builtins with a 64-bit entry (`<func>_win64`): the derived ones, and those of the
    // hand-written ones that have one.
    let mut wide: std::collections::HashSet<String> = std::collections::HashSet::new();
    // Each source root's top-level files and directories (the core's src, then the split-out
    // crates': their modules are winapi's, under the facade).
    let mut tops: Vec<(usize, PathBuf)> = Vec::new();
    for (root, src) in srcs.iter().enumerate() {
        let mut t: Vec<_> = std::fs::read_dir(src)
            .unwrap()
            .map(|e| (root, e.unwrap().path()))
            .collect();
        t.sort();
        tops.extend(t);
    }
    // A module (a top-level .rs file, or a directory with a mod.rs; lib.rs is each crate's root,
    // not a module) under two roots would be two crates' `winapi::<name>`, of which the facade
    // re-exports one. A unit-test file (tests.rs, *_tests.rs, #[path]-included by its module) or a
    // data directory is no `winapi::<name>`: two crates may each have one of a name.
    let mut module_root: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (root, top) in &tops {
        let name = top.file_stem().unwrap().to_str().unwrap().to_string();
        let module = if top.is_dir() {
            top.join("mod.rs").is_file()
        } else {
            top.extension().is_some_and(|e| e == "rs")
        };
        if !module || name == "lib" || name == "tests" || name.ends_with("_tests") {
            continue;
        }
        if let Some(&r) = module_root.get(&name) {
            if r != *root {
                panic!(
                    "module {name} is defined under both {} and {}: one crate per module",
                    srcs[r].display(),
                    srcs[*root].display()
                );
            }
        }
        module_root.insert(name, *root);
    }
    // The root each key came from: a key twice in one root is one builtin (cfg-paired
    // definitions); in two roots it is two crates defining the same builtin, and the table would
    // keep one of them silently.
    let mut root_of: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (root, top) in tops {
        let name = top.file_stem().unwrap().to_str().unwrap().to_string();
        let mut files = Vec::new();
        if top.is_dir() {
            rs_files(&top, &mut files);
        } else if top.extension().is_some_and(|e| e == "rs") {
            files.push(top.clone());
        }
        for file in files {
            let text = std::fs::read_to_string(&file).unwrap();
            for (iface, func, derived) in builtins_in(&text) {
                let (key, path) = match &iface {
                    Some(i) => (
                        format!("{name}::{i}::{func}"),
                        format!("{name}::{i}::{func}"),
                    ),
                    None => (format!("{name}::{func}"), format!("{name}::{func}")),
                };
                let (value, pops) = if derived {
                    (format!("crate::{path}_STUB"), format!("crate::{path}_POPS"))
                } else {
                    ("0".to_string(), "u16::MAX".to_string())
                };
                if let Some(&r) = root_of.get(&key) {
                    if r != root {
                        panic!(
                            "builtin {key} is defined under both {} and {}: one crate per builtin",
                            srcs[r].display(),
                            srcs[root].display()
                        );
                    }
                }
                root_of.insert(key.clone(), root);
                if derived || text.contains(&format!("pub fn {func}_win64(ctx: &mut Context)")) {
                    assert!(
                        derived || text.contains(&format!("pub const {func}_CUT64: u32 =")),
                        "winapi build.rs: {key}: `{func}_win64` is written by hand, so beside it has to \
                         be `pub const {func}_CUT64: u32`: the arguments (bit 0: the first) of which it \
                         takes 32 bits only"
                    );
                    wide.insert(key.clone());
                }
                entries.push((key, value, pops));
            }
        }
    }
    let more: std::collections::HashMap<&str, &Row> =
        more.iter().map(|r| (r.key.as_str(), r)).collect();
    for key in more.keys() {
        if root_of.contains_key(*key) {
            panic!("builtin {key} is defined in the sources, and beside them");
        }
        entries.push((key.to_string(), "0".to_string(), "u16::MAX".to_string()));
    }
    entries.sort();
    entries.dedup_by(|a, b| a.0 == b.0);
    let mut out = String::from(
        "// Generated by winapi's build.rs (export_kinds).\n\
         /// Every builtin (\"dll::func\"), sorted, with its stub kind (`stub_kind`).\n\
         pub const EXPORT_KINDS: &[(&str, u8)] = &[\n",
    );
    for (key, value, _) in &entries {
        out.push_str(&format!("    ({key:?}, {value}),\n"));
    }
    out.push_str(
        "];\n\
         /// The same builtins with the bytes each pops beyond its return address (the\n\
         /// `<func>_POPS` constant `#[dllexport]` emits); u16::MAX: written by hand, not known.\n\
         pub const EXPORT_POPS: &[(&str, u16)] = &[\n",
    );
    for (key, _, pops) in &entries {
        out.push_str(&format!("    ({key:?}, {pops}),\n"));
    }
    out.push_str("];\n");

    // The same builtins with their 32-bit entries (feature builtin-table): for a host that
    // resolves a program's imports at run time instead of through tc (win32/pe-interp). The
    // name is the function's path in winapi, as tc's generated code calls it.
    let mut table = String::from(
        "// Generated by winapi's build.rs (export_kinds).\n\
         /// Every builtin (\"dll::func\"), sorted, with its stdcall entry (feature builtin-table).\n\
         pub const BUILTIN_TABLE: &[(&str, runtime::ContFn)] = &[\n",
    );
    for (key, ..) in &entries {
        let entry = match more.get(key.as_str()) {
            Some(r) => r.entry32.clone(),
            None => format!("{key}_stdcall"),
        };
        table.push_str(&format!(
            "    ({key:?}, crate::{entry} as runtime::ContFn),\n"
        ));
    }
    table.push_str(
        "];\n\
         /// The same builtins' entries for 64-bit programs, by the same index; None: written by\n\
         /// hand for 32-bit programs only.\n\
         #[cfg(feature = \"x64\")]\n\
         pub const BUILTIN_TABLE64: &[Option<runtime::ContFn>] = &[\n",
    );
    for (key, ..) in &entries {
        if let Some(r) = more.get(key.as_str()) {
            let entry = &r.entry64;
            table.push_str(&format!("    Some(crate::{entry} as runtime::ContFn),\n"));
        } else if wide.contains(key) {
            table.push_str(&format!(
                "    Some(crate::{key}_win64 as runtime::ContFn),\n"
            ));
        } else {
            table.push_str("    None,\n");
        }
    }
    table.push_str(
        "];\n\
         /// By the same index, the arguments (bit 0: the first) of which the function takes 32 bits\n\
         /// only from a 64-bit program (`<func>_CUT64`); u32::MAX: not known (printf's family).\n\
         #[cfg(feature = \"x64\")]\n\
         pub const BUILTIN_CUT64: &[u32] = &[\n",
    );
    for (key, ..) in &entries {
        if wide.contains(key) {
            table.push_str(&format!("    crate::{key}_CUT64,\n"));
        } else {
            table.push_str("    0,\n");
        }
    }
    table.push_str("];\n");
    (out, table)
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    v.sort();
    for p in v {
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|e| e == "rs") {
            out.push(p);
        }
    }
}

/// The builtins defined in a source file: (interface module, function, whether through
/// `#[win32_derive::dllexport]`). The same patterns as tools/winapi_have.py.
fn builtins_in(text: &str) -> Vec<(Option<String>, String, bool)> {
    let b = text.as_bytes();
    // Top-level inline modules (`pub mod X {` at the start of a line): COM interfaces.
    let mut mods: Vec<(usize, usize, String)> = Vec::new();
    let mut at = 0;
    while let Some(k) = text[at..].find("\npub mod ") {
        let start = at + k + "\npub mod ".len();
        at = start;
        let ident: String = text[start..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if !text[start + ident.len()..].starts_with(" {") {
            continue;
        }
        let open = start + ident.len() + 2;
        mods.push((open, matching_brace(b, open), ident));
    }
    let iface_at = |pos: usize| {
        mods.iter()
            .find(|(s, e, _)| (*s..*e).contains(&pos))
            .map(|(_, _, n)| n.clone())
    };
    let mut found = Vec::new();
    const ATTR: &str = "#[win32_derive::dllexport";
    let mut at = 0;
    while let Some(k) = text[at..].find(ATTR) {
        let pos = at + k;
        at = pos + ATTR.len();
        let Some(close) = text[at..].find(']') else {
            break;
        };
        let mut i = at + close + 1;
        // Further attributes, comments and whitespace, then `pub [unsafe] fn <name>` (a doc
        // comment between the attribute and the function must not hide the builtin).
        loop {
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if text[i..].starts_with("//") {
                i += text[i..].find('\n').unwrap_or(text.len() - i);
            } else if text[i..].starts_with("#[") {
                match text[i..].find(']') {
                    Some(c) => i += c + 1,
                    None => break,
                }
            } else {
                break;
            }
        }
        let mut rest = &text[i..];
        let Some(r) = rest.strip_prefix("pub ") else {
            continue;
        };
        rest = r.strip_prefix("unsafe ").unwrap_or(r);
        let Some(r) = rest.strip_prefix("fn ") else {
            continue;
        };
        let name: String = r
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        found.push((iface_at(pos), name, true));
    }
    // Hand-written builtins.
    const HAND: &str = "(ctx: &mut Context) -> Cont";
    let mut at = 0;
    while let Some(k) = text[at..].find("pub fn ") {
        let start = at + k + "pub fn ".len();
        at = start;
        let name: String = text[start..]
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        if let Some(func) = name.strip_suffix("_stdcall") {
            // A `pub fn *_stdcall` spelled any other way would be left out of the builtin
            // table without a word (issue 0581: `-> runtime::Cont` kept _CxxThrowException
            // unbound): refuse to build instead.
            assert!(
                text[start + name.len()..].starts_with(HAND),
                "winapi build.rs: hand-written builtin `{name}` must be declared exactly \
                 `pub fn {name}(ctx: &mut Context) -> Cont` to be listed (issue 0581)"
            );
            found.push((None, func.to_string(), false));
        }
    }
    found
}

/// The index after the `}` closing the brace before `open` (skipping strings, character
/// literals of braces and line comments).
fn matching_brace(b: &[u8], open: usize) -> usize {
    let mut depth = 1;
    let mut i = open;
    while i < b.len() && depth > 0 {
        match b[i] {
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'\'' if matches!(b.get(i + 1), Some(b'{' | b'}')) && b.get(i + 2) == Some(&b'\'') => {
                i += 2;
            }
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        i += 1;
    }
    i
}
