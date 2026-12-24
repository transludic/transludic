//! The tables a program starts with, as Rust constants: the code map (runtime codemap.rs) and
//! the builtin DLLs' exports (winapi export_table.rs). They are complete here, so that a start
//! has nothing to sort, count or copy.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write;

use anyhow::{Result, bail};
use runtime::codemap::{GRANULE_BITS, MAX_GAP};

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
            "runtime::CodeTable {{ first: {first:#x}, starts: &[{starts}], rows: &[{words}], fns: &FNS }},"
        )?;
    }
    Ok(format!(
        "{{\nstatic FNS: [{ty}; {}] = [{}];\nruntime::CodeMap(&[\n{tables}])\n}}",
        fns.len(),
        fns.join(", ")
    ))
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
