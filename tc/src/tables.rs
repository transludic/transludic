//! The tables a program starts with, as Rust constants: the code map (runtime codemap.rs) and
//! the builtin DLLs' exports (winapi export_table.rs). They are complete here, so that a start
//! has nothing to sort, count or copy.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use anyhow::{Result, bail};
use runtime::codemap::{GRANULE_BITS, IR_FLAGS_CLEAR, IR_FLAGS_CLEAR_DF, MAX_GAP};

/// One row of an x86-64 register-form `FUNCS` table: either a Rust `FuncFn` (e.g.
/// `runtime::interp_api::dropped` or a non-lowered `f_X`) or a register-form IR body symbol
/// (`tr_X` / `tm_X`) with its flag-clearing rule (`IR_FLAGS_*`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CodeRow {
    Rust(String),
    Ir { body: String, flags: u8 },
}

/// A `runtime::CodeMap` expression with `rows` (address, the name of its `ty`, a function
/// type). Refuses rows that aren't in ascending order, or not in `range`: a program's modules
/// have separate images, which is how a lookup finds the module.
pub fn code_map(rows: &[(u32, String)], ty: &str, range: std::ops::Range<u64>) -> Result<String> {
    if let Some(w) = rows.windows(2).find(|w| w[0].0 >= w[1].0) {
        bail!(
            "code table out of order: {:#x} before {:#x}",
            w[0].0,
            w[1].0
        );
    }
    if let Some(r) = rows.iter().find(|r| !range.contains(&u64::from(r.0))) {
        bail!("code table: {:#x} is outside its module's image", r.0);
    }
    if rows.is_empty() {
        return Ok("runtime::CodeMap::EMPTY".to_string());
    }
    let mut fns: Vec<&str> = Vec::new();
    let mut numbers: HashMap<&str, u32> = HashMap::new();
    let mut tables = String::new();
    let granule = |r: &(u32, String)| r.0 >> GRANULE_BITS;
    for part in rows.chunk_by(|a, b| granule(b) - granule(a) <= MAX_GAP) {
        let first = granule(&part[0]);
        let (mut starts, mut words) = (String::new(), String::new());
        let mut granules = 0;
        for (i, r) in part.iter().enumerate() {
            while granules <= granule(r) - first {
                write!(starts, "{i},")?;
                granules += 1;
            }
            let number = *numbers.entry(&r.1).or_insert_with(|| {
                fns.push(&r.1);
                fns.len() as u32 - 1
            });
            if number >> (32 - GRANULE_BITS) != 0 {
                bail!("code table: too many functions");
            }
            let low = r.0 & ((1 << GRANULE_BITS) - 1);
            write!(words, "{:#x},", number << GRANULE_BITS | low)?;
        }
        write!(starts, "{}", part.len())?;
        writeln!(
            tables,
            "runtime::CodeTable {{ first: {first:#x}, starts: &[{starts}], rows: &[{words}], fns: &FNS, ir: None }},"
        )?;
    }
    Ok(format!(
        "{{\nstatic FNS: [{ty}; {}] = [{}];\nruntime::CodeMap(&[\n{tables}])\n}}",
        fns.len(),
        fns.join(", ")
    ))
}

/// A `runtime::CodeMap<FuncFn>` expression for a module whose lowered functions use the shared
/// LLVM entry adapter `@tcir_enter` and compact 4-byte PC-relative body table `@{table_sym}`.
/// Returns the Rust expression and the ordered list of IR body symbols to emit into `@{table_sym}`.
pub fn code_map_ir(
    rows: &[(u32, CodeRow)],
    table_sym: &str,
    range: std::ops::Range<u64>,
) -> Result<(String, Vec<String>)> {
    if let Some(w) = rows.windows(2).find(|w| w[0].0 >= w[1].0) {
        bail!(
            "code table out of order: {:#x} before {:#x}",
            w[0].0,
            w[1].0
        );
    }
    if let Some(r) = rows.iter().find(|r| !range.contains(&u64::from(r.0))) {
        bail!("code table: {:#x} is outside its module's image", r.0);
    }
    if rows.is_empty() {
        return Ok(("runtime::CodeMap::EMPTY".to_string(), Vec::new()));
    }
    let mut fns: Vec<&str> = Vec::new();
    let mut rust_numbers: HashMap<&str, u32> = HashMap::new();
    let mut buckets: [Vec<&str>; 3] = Default::default();
    let mut ir_seen: [HashMap<&str, ()>; 3] = Default::default();
    for (_, row) in rows {
        match row {
            CodeRow::Rust(name) => {
                rust_numbers.entry(name.as_str()).or_insert_with(|| {
                    fns.push(name.as_str());
                    fns.len() as u32 - 1
                });
            }
            CodeRow::Ir { body, flags } => {
                let b = match *flags {
                    IR_FLAGS_CLEAR => 0,
                    IR_FLAGS_CLEAR_DF => 1,
                    _ => 2,
                };
                ir_seen[b].entry(body.as_str()).or_insert_with(|| {
                    buckets[b].push(body.as_str());
                });
            }
        }
    }
    let clear_flags_end = buckets[0].len() as u32;
    let clear_df_end = clear_flags_end + buckets[1].len() as u32;
    let mut bodies: Vec<String> = Vec::with_capacity(buckets.iter().map(Vec::len).sum());
    let mut ir_numbers: HashMap<(&str, u8), u32> = HashMap::new();
    let base = fns.len() as u32;
    for (b, list) in buckets.into_iter().enumerate() {
        let mode = match b {
            0 => IR_FLAGS_CLEAR,
            1 => IR_FLAGS_CLEAR_DF,
            _ => runtime::codemap::IR_FLAGS_KEEP,
        };
        for sym in list {
            let num = base + bodies.len() as u32;
            ir_numbers.insert((sym, mode), num);
            bodies.push(sym.to_string());
        }
    }
    if bodies.is_empty() {
        let plain: Vec<(u32, String)> = rows
            .iter()
            .map(|(a, r)| match r {
                CodeRow::Rust(s) => (*a, s.clone()),
                CodeRow::Ir { .. } => unreachable!(),
            })
            .collect();
        return Ok((code_map(&plain, "FuncFn", range)?, Vec::new()));
    }
    let mut tables = String::new();
    let granule = |r: &(u32, CodeRow)| r.0 >> GRANULE_BITS;
    for part in rows.chunk_by(|a, b| granule(b) - granule(a) <= MAX_GAP) {
        let first = granule(&part[0]);
        let (mut starts, mut words) = (String::new(), String::new());
        let mut granules = 0;
        for (i, r) in part.iter().enumerate() {
            while granules <= granule(r) - first {
                write!(starts, "{i},")?;
                granules += 1;
            }
            let number = match &r.1 {
                CodeRow::Rust(name) => rust_numbers[name.as_str()],
                CodeRow::Ir { body, flags } => {
                    let mode = match *flags {
                        IR_FLAGS_CLEAR => IR_FLAGS_CLEAR,
                        IR_FLAGS_CLEAR_DF => IR_FLAGS_CLEAR_DF,
                        _ => runtime::codemap::IR_FLAGS_KEEP,
                    };
                    ir_numbers[&(body.as_str(), mode)]
                }
            };
            if number >> (32 - GRANULE_BITS) != 0 {
                bail!("code table: too many functions");
            }
            let low = r.0 & ((1 << GRANULE_BITS) - 1);
            write!(words, "{:#x},", number << GRANULE_BITS | low)?;
        }
        write!(starts, "{}", part.len())?;
        writeln!(
            tables,
            "runtime::CodeTable {{ first: {first:#x}, starts: &[{starts}], rows: &[{words}], fns: &FNS, ir: Some(&IR) }},"
        )?;
    }
    let expr = format!(
        "{{\n\
         unsafe extern \"C-unwind\" {{ fn tcir_enter(st: *mut u8, mem: *mut u8, entry: u32, body: *const u8) -> u64; }}\n\
         unsafe extern \"C\" {{ static {table_sym}: [i32; {}]; }}\n\
         static FNS: [FuncFn; {}] = [{}];\n\
         static IR: runtime::IrBodies = runtime::IrBodies {{\n\
             enter: tcir_enter,\n\
             table: unsafe {{ (&raw const {table_sym}) as *const i32 }},\n\
             len: {},\n\
             clear_flags_end: {clear_flags_end},\n\
             clear_df_end: {clear_df_end},\n\
         }};\n\
         runtime::CodeMap(&[\n{tables}])\n}}",
        bodies.len(),
        fns.len(),
        fns.join(", "),
        bodies.len(),
    );
    Ok((expr, bodies))
}

/// The builtin DLLs a program has loaded, each with its exports by name, in the order their
/// module handles have.
#[derive(Default)]
pub struct Exports(Vec<(String, BTreeMap<String, u32>)>);

impl Exports {
    /// `dll` is loaded; its exports, to add to.
    pub fn module(&mut self, dll: &str) -> &mut BTreeMap<String, u32> {
        let name = dll.to_ascii_lowercase();
        let name = name.strip_suffix(".dll").unwrap_or(&name);
        let i = self.0.iter().position(|(d, _)| d == name);
        let i = i.unwrap_or_else(|| {
            self.0.push((name.to_string(), BTreeMap::new()));
            self.0.len() - 1
        });
        &mut self.0[i].1
    }

    /// An item `pub static EXPORTS: &[winapi::kernel32::ModuleExports]`.
    pub fn text(&self) -> String {
        let (mut items, mut list) = (String::new(), String::new());
        for (i, (dll, exports)) in self.0.iter().enumerate() {
            let same = self.0[..i].iter().position(|(_, e)| e == exports);
            let value = match same {
                // (msvcr71's are msvcrt's.)
                Some(j) => {
                    format!("winapi::kernel32::ModuleExports {{ dll: {dll:?}, ..EXPORTS_{j} }}")
                }
                None => {
                    let rows: String = (exports.iter())
                        .map(|(name, addr)| format!("({name:?}, {addr:#x}),\n"))
                        .collect();
                    format!("winapi::module_exports!({dll:?}, [\n{rows}])")
                }
            };
            let _ = writeln!(
                items,
                "const EXPORTS_{i}: winapi::kernel32::ModuleExports = {value};"
            );
            let _ = write!(list, "EXPORTS_{i}, ");
        }
        format!(
            "{items}pub static EXPORTS: &[winapi::kernel32::ModuleExports] = &[{}];\n",
            list.trim_end_matches(", ")
        )
    }
}

/// The rows of the code map `const <name>: CodeMap<..>` in generated Rust.
#[cfg(test)]
pub fn read_code_map(text: &str, name: &str) -> Vec<(u32, String)> {
    let text: String = text.split_whitespace().collect();
    let at = text.find(&format!("const{name}:")).expect("no code map");
    let text = &text[at..];
    let text = &text[..text.find("};").unwrap_or(text.len())];
    let list = |text: &str, before: &str| -> Vec<String> {
        let Some((_, rest)) = text.split_once(before) else {
            return Vec::new();
        };
        rest[..rest.find(']').unwrap()]
            .split(',')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect()
    };
    let number = |w: &String| match w.strip_prefix("0x") {
        Some(hex) => u32::from_str_radix(&hex.replace('_', ""), 16).unwrap(),
        None => w.parse().unwrap(),
    };
    let fns = list(&text[text.find("staticFNS").unwrap_or(0)..], "]=[");
    let mut rows = Vec::new();
    for table in text.split("CodeTable{first:").skip(1) {
        let first = number(&table[..table.find(',').unwrap()].to_string());
        let starts: Vec<u32> = list(table, "starts:&[").iter().map(number).collect();
        let words: Vec<u32> = list(table, "rows:&[").iter().map(number).collect();
        for (g, w) in starts.windows(2).enumerate() {
            for &word in &words[w[0] as usize..w[1] as usize] {
                rows.push((
                    (first + g as u32) << GRANULE_BITS | word & 0xff,
                    fns[(word >> GRANULE_BITS) as usize].clone(),
                ));
            }
        }
    }
    rows
}

/// Parsed x86-64 `const <name>: CodeMap<FuncFn>` using `IrBodies` (for `tests_refused.rs`).
#[cfg(test)]
pub struct ParsedIrMap {
    pub table_sym: String,
    pub len: u32,
    pub clear_flags_end: u32,
    pub clear_df_end: u32,
    pub fns: Vec<String>,
    pub tables: Vec<(u32, Vec<u32>, Vec<u32>)>,
}

/// Parses the `#[cfg(target_arch = "x86_64")]` `const <name>` table when it uses `IrBodies`.
#[cfg(test)]
pub fn read_ir_code_map(text: &str, name: &str) -> Option<ParsedIrMap> {
    let compact: String = text.split_whitespace().collect();
    let needle = format!("const{name}:");
    let mut rest = compact.as_str();
    while let Some(at) = rest.find(&needle) {
        let block = &rest[at..];
        let end = block.find("])};").map_or(block.len(), |i| i + 4);
        let chunk = &block[..end];
        if chunk.contains("staticIR:runtime::IrBodies") {
            let list = |text: &str, before: &str| -> Vec<String> {
                let Some((_, r)) = text.split_once(before) else {
                    return Vec::new();
                };
                r[..r.find(']').unwrap()]
                    .split(',')
                    .filter(|w| !w.is_empty())
                    .map(str::to_string)
                    .collect()
            };
            let number = |w: &str| match w.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(&hex.replace('_', ""), 16).unwrap(),
                None => w.parse().unwrap(),
            };
            let after_sym = chunk.split_once("extern\"C\"{static")?.1;
            let table_sym = after_sym[..after_sym.find(':').unwrap()].to_string();
            let field = |k: &str| {
                let r = chunk.split_once(k).unwrap().1;
                number(&r[..r.find([',', '}']).unwrap()])
            };
            let len = field("len:");
            let clear_flags_end = field("clear_flags_end:");
            let clear_df_end = field("clear_df_end:");
            let fns = list(&chunk[chunk.find("staticFNS").unwrap_or(0)..], "]=[");
            let mut tables = Vec::new();
            for table in chunk.split("CodeTable{first:").skip(1) {
                let first = number(&table[..table.find(',').unwrap()]);
                let starts: Vec<u32> = list(table, "starts:&[").iter().map(|s| number(s)).collect();
                let words: Vec<u32> = list(table, "rows:&[").iter().map(|s| number(s)).collect();
                tables.push((first, starts, words));
            }
            return Some(ParsedIrMap {
                table_sym,
                len,
                clear_flags_end,
                clear_df_end,
                fns,
                tables,
            });
        }
        rest = &block[needle.len()..];
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: std::ops::Range<u64> = 0..1 << 32;

    fn rows(list: &[(u32, &str)]) -> Vec<(u32, String)> {
        list.iter().map(|(a, f)| (*a, f.to_string())).collect()
    }

    /// What is written is what the runtime makes of the same rows, and names each function
    /// once.
    #[test]
    fn code_map_as_the_runtime_has_it() {
        let rows = rows(&[
            (0x40_1000, "f_1"),
            (0x40_10ff, "f_1"),
            (0x40_1100, "f_2"),
            (0x40_1400, "f_1"),
            // Far enough for a table of its own.
            (0x50_0000, "f_3"),
        ]);
        let text = code_map(&rows, "FuncFn", 0x40_0000..0x50_0001).unwrap();
        assert!(text.contains("static FNS: [FuncFn; 3] = [f_1, f_2, f_3];"));
        let made = runtime::CodeMap::made(&rows.iter().map(|r| (r.0, ())).collect::<Vec<_>>());
        assert_eq!(made.0.len(), 2);
        for t in made.0 {
            let starts: Vec<String> = t.starts.iter().map(u32::to_string).collect();
            let table = format!("first: {:#x}, starts: &[{}]", t.first, starts.join(","));
            assert!(text.contains(&table), "no {table} in {text}");
        }
        let text = format!("const FUNCS: CodeMap<FuncFn> = {text};");
        assert_eq!(read_code_map(&text, "FUNCS"), rows);
        assert_eq!(
            code_map(&[], "FuncFn", ALL).unwrap(),
            "runtime::CodeMap::EMPTY"
        );
    }

    /// The build fails here for rows a lookup couldn't find.
    #[test]
    fn a_code_map_out_of_order_is_refused() {
        for bad in [
            &[(0x2000, "f"), (0x1000, "g")][..],
            &[(0x1000, "f"), (0x1000, "g")],
        ] {
            let e = code_map(&rows(bad), "FuncFn", ALL).unwrap_err().to_string();
            assert!(e.contains("out of order"), "{e}");
        }
        let e = code_map(
            &rows(&[(0x1000, "f"), (0x3000, "g")]),
            "FuncFn",
            0x1000..0x3000,
        );
        assert!(e.unwrap_err().to_string().contains("outside"));
    }

    #[test]
    fn code_map_ir_groups_flags_and_parses() {
        use runtime::codemap::{IR_FLAGS_CLEAR, IR_FLAGS_CLEAR_DF, IR_FLAGS_KEEP};
        let rows = vec![
            (
                0x40_1000,
                CodeRow::Ir {
                    body: "tr_401000".into(),
                    flags: IR_FLAGS_CLEAR_DF,
                },
            ),
            (
                0x40_1010,
                CodeRow::Ir {
                    body: "tm_401000".into(),
                    flags: IR_FLAGS_KEEP,
                },
            ),
            (
                0x40_1020,
                CodeRow::Rust("runtime::interp_api::dropped".into()),
            ),
            (
                0x40_1030,
                CodeRow::Ir {
                    body: "tr_401030".into(),
                    flags: IR_FLAGS_CLEAR,
                },
            ),
            (0x40_1040, CodeRow::Rust("f_401040".into())),
        ];
        let (expr, bodies) =
            code_map_ir(&rows, "tcir_bodies_401000", 0x40_0000..0x41_0000).unwrap();
        assert_eq!(bodies, ["tr_401030", "tr_401000", "tm_401000"]);
        let text = format!("const FUNCS: runtime::CodeMap<FuncFn> = {expr};");
        let parsed = read_ir_code_map(&text, "FUNCS").expect("parsed");
        assert_eq!(parsed.table_sym, "tcir_bodies_401000");
        assert_eq!(parsed.len, 3);
        assert_eq!(parsed.clear_flags_end, 1);
        assert_eq!(parsed.clear_df_end, 2);
        assert_eq!(parsed.fns, ["runtime::interp_api::dropped", "f_401040"]);
        assert_eq!(parsed.tables.len(), 1);
        assert_eq!(parsed.tables[0].2.len(), 5);
    }

    #[test]
    fn exports_are_sorted_and_shared() {
        let mut e = Exports::default();
        e.module("msvcrt").insert("malloc".into(), 2);
        e.module("MSVCRT.dll").insert("_exit".into(), 1);
        e.module("user32");
        e.module("msvcr71")
            .extend([("malloc".into(), 2), ("_exit".into(), 1)]);
        let text = e.text();
        assert!(
            text.contains(
                "module_exports!(\"msvcrt\", [\n(\"_exit\", 0x1),\n(\"malloc\", 0x2),\n])"
            ),
            "{text}"
        );
        assert!(text.contains("module_exports!(\"user32\", [\n])"));
        assert!(text.contains("ModuleExports { dll: \"msvcr71\", ..EXPORTS_0 }"));
        assert!(text.contains("= &[EXPORTS_0, EXPORTS_1, EXPORTS_2];"));
    }
}
