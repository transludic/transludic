//! Replays of real games' API calls against our builtins, with Wine's answers as the reference.
//!
//! The fixtures (win32/winapi/tests/wtrace/<dll>.json) come from deusex-web's
//! tools/wtrace: catalog games ran under Wine with a hook DLL that recorded each call's argument
//! shapes (tools/wtrace/c/wtrace.c); the shapes were deduplicated and their strings synthesised
//! (tools/wtrace/shapes.py: no game data), then executed on Wine by a driver
//! (tools/wtrace/c/oracle.c) that recorded the result, the bytes popped, the last error and the
//! output buffers. Here each call runs against the builtin of the same name, from the same
//! buffers, and must give the same answers.
//!
//! Calls with "games": 0 come from wtrace's own stand-in program (tools/wtrace/c/testgame.c), not a
//! game. A function we don't implement yet is skipped (listed as pending); once it is implemented its
//! fixture calls run. A known divergence is listed in KNOWN with its issue: it must still fail
//! (a fixed one has to come off the list).

use crate::test_util::{STACK, context, in_own_process, push_call};
use runtime::Context;
use std::collections::BTreeMap;

/// Divergences from Wine already filed: (function, issue). One entry per issue.
const KNOWN: &[(&str, &str)] = &[
    ("kernel32!GetStringTypeA", "0506"),
    ("kernel32!SetThreadExecutionState", "0507"),
    ("kernel32!GetProfileIntA", "0508"),
    ("user32!GetWindowTextLengthA", "0555"),
    ("gdi32!SetSystemPaletteUse", "0556"),
];

/// Where the call's buffers go (below the stack at 0x8000; the process heap is 0x9000..0xf000).
const ARENA: u32 = 0x2000;
const ARENA_END: u32 = 0x7800;
const SENTINEL: u32 = 0xE0E0_E0E0;

// ---------------------------------------------------------------- a small JSON reader

#[derive(Debug, Clone)]
enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(BTreeMap<String, J>),
}

impl J {
    fn get(&self, k: &str) -> &J {
        match self {
            J::Obj(m) => m.get(k).unwrap_or(&J::Null),
            _ => &J::Null,
        }
    }
    fn arr(&self) -> &[J] {
        match self {
            J::Arr(v) => v,
            _ => &[],
        }
    }
    fn str(&self) -> &str {
        match self {
            J::Str(s) => s,
            _ => "",
        }
    }
    fn num(&self) -> Option<f64> {
        match self {
            J::Num(n) => Some(*n),
            _ => None,
        }
    }
    fn is_null(&self) -> bool {
        matches!(self, J::Null)
    }
}

fn parse_json(s: &str) -> J {
    let b = s.as_bytes();
    let mut i = 0;
    value(b, &mut i)
}

fn ws(b: &[u8], i: &mut usize) {
    while *i < b.len() && b[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn value(b: &[u8], i: &mut usize) -> J {
    ws(b, i);
    match b[*i] {
        b'{' => {
            *i += 1;
            let mut m = BTreeMap::new();
            loop {
                ws(b, i);
                if b[*i] == b'}' {
                    *i += 1;
                    break;
                }
                let J::Str(k) = value(b, i) else {
                    panic!("json: key")
                };
                ws(b, i);
                assert_eq!(b[*i], b':');
                *i += 1;
                let v = value(b, i);
                m.insert(k, v);
                ws(b, i);
                if b[*i] == b',' {
                    *i += 1;
                }
            }
            J::Obj(m)
        }
        b'[' => {
            *i += 1;
            let mut v = Vec::new();
            loop {
                ws(b, i);
                if b[*i] == b']' {
                    *i += 1;
                    break;
                }
                v.push(value(b, i));
                ws(b, i);
                if b[*i] == b',' {
                    *i += 1;
                }
            }
            J::Arr(v)
        }
        b'"' => {
            *i += 1;
            let mut s = String::new();
            while b[*i] != b'"' {
                if b[*i] == b'\\' {
                    *i += 1;
                    match b[*i] {
                        b'n' => s.push('\n'),
                        b't' => s.push('\t'),
                        b'u' => {
                            let h = std::str::from_utf8(&b[*i + 1..*i + 5]).unwrap();
                            s.push(
                                char::from_u32(u32::from_str_radix(h, 16).unwrap()).unwrap_or('?'),
                            );
                            *i += 4;
                        }
                        c => s.push(c as char),
                    }
                } else {
                    s.push(b[*i] as char);
                }
                *i += 1;
            }
            *i += 1;
            J::Str(s)
        }
        b'n' => {
            *i += 4;
            J::Null
        }
        b't' => {
            *i += 4;
            J::Bool(true)
        }
        b'f' => {
            *i += 5;
            J::Bool(false)
        }
        _ => {
            let st = *i;
            while *i < b.len()
                && (b[*i] == b'-'
                    || b[*i] == b'.'
                    || b[*i] == b'e'
                    || b[*i] == b'+'
                    || b[*i].is_ascii_digit())
            {
                *i += 1;
            }
            J::Num(std::str::from_utf8(&b[st..*i]).unwrap().parse().unwrap())
        }
    }
}

fn unhex(h: &str) -> Vec<u8> {
    (0..h.len() / 2)
        .map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).unwrap())
        .collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

// ---------------------------------------------------------------- replay

fn builtin(fn_key: &str) -> Option<runtime::ContFn> {
    let key = fn_key.replace('!', "::");
    crate::BUILTIN_TABLE
        .binary_search_by(|(k, _)| (*k).cmp(key.as_str()))
        .ok()
        .map(|i| crate::BUILTIN_TABLE[i].1)
}

struct Layout {
    base: Vec<u32>,
    size: Vec<u32>,
}

/// The buffers as the oracle driver lays them out: each 16-byte aligned, 16 bytes apart.
fn place(ctx: &mut Context, bufs: &[J]) -> Option<Layout> {
    ctx.memory[ARENA..][..(ARENA_END - ARENA) as usize].fill(0);
    let mut l = Layout {
        base: vec![],
        size: vec![],
    };
    let mut at = ARENA;
    for b in bufs {
        let size = b.get("size").num()? as u32;
        if at + size > ARENA_END {
            return None;
        }
        let fill = u8::from_str_radix(b.get("fill").str(), 16).unwrap_or(0xcc);
        ctx.memory[at..][..size as usize].fill(fill);
        let init = unhex(b.get("init").str());
        for (k, &byte) in init.iter().take(size as usize).enumerate() {
            ctx.memory.write::<u8>(at + k as u32, byte);
        }
        l.base.push(at);
        l.size.push(size);
        at = (at + size + 16 + 15) & !15;
    }
    for (i, b) in bufs.iter().enumerate() {
        for f in b.get("fix").arr() {
            let off = f.arr()[0].num()? as u32;
            let target = f.arr()[1].num()? as usize;
            ctx.memory.write::<u32>(l.base[i] + off, l.base[target]);
        }
    }
    Some(l)
}

/// The result as the fixture's return kind compares it (the same as tools/wtrace summarise).
fn ret_value(
    ctx: &mut Context,
    kind: &str,
    eax: u32,
    edx: u32,
    st0: Option<u64>,
    l: &Layout,
) -> String {
    match kind {
        "u32" | "i32" => format!("{eax}"),
        "u16" => format!("{}", eax & 0xffff),
        "u8" => format!("{}", eax & 0xff),
        "nz" => format!("{}", (eax != 0) as u32),
        "sign" => format!("{}", (eax as i32).signum()),
        "i64" => format!("{}", (edx as u64) << 32 | eax as u64),
        "f64" => format!("\"{:016x}\"", st0.unwrap_or(0)),
        "void" => "null".into(),
        _ => {
            // ptr, strp, wstrp
            if eax == 0 {
                return "null".into();
            }
            for (i, &b) in l.base.iter().enumerate() {
                if eax >= b && eax <= b + l.size[i] {
                    return format!("[{i},{}]", eax - b);
                }
            }
            let _ = ctx;
            "\"other\"".into()
        }
    }
}

fn json_ret(j: &J) -> String {
    match j {
        J::Null => "null".into(),
        J::Num(n) => format!("{}", *n as i64),
        J::Str(s) => format!("\"{s}\""),
        J::Arr(v) => format!(
            "[{},{}]",
            v[0].num().unwrap_or(-1.0) as i64,
            v[1].num().unwrap_or(-1.0) as i64
        ),
        J::Bool(b) => format!("{b}"),
        J::Obj(_) => "?".into(),
    }
}

fn read_str(ctx: &Context, mut p: u32, wide: bool) -> String {
    let mut out = vec![];
    loop {
        let n = if wide { 2 } else { 1 };
        let u: Vec<u8> = (0..n).map(|k| ctx.memory.read::<u8>(p + k)).collect();
        if u.iter().all(|&x| x == 0) || out.len() > 8192 {
            break;
        }
        out.extend(u);
        p += n;
    }
    hex(&out)
}

/// One fixture call against our builtin: the differences from Wine's answer (empty: same).
fn replay(ctx: &mut Context, call: &J, f: runtime::ContFn) -> Vec<String> {
    let mut diffs = vec![];
    let wine = call.get("wine");
    if !wine.get("fault").is_null() {
        return diffs; // Wine faulted: nothing to compare against
    }
    let Some(l) = place(ctx, call.get("bufs").arr()) else {
        return vec!["buffers don't fit the test arena".into()];
    };
    let mut objs = vec![];
    let mut slots = vec![];
    for sl in call.get("slots").arr() {
        let sl = sl.arr();
        let v = match sl[0].str() {
            "u" => u32::from_str_radix(sl[1].str(), 16).unwrap_or(0),
            "b" => l.base[sl[1].num().unwrap_or(0.0) as usize] + sl[2].num().unwrap_or(0.0) as u32,
            _ => match sl[1].str() {
                "heap" => crate::kernel32::lock().process_heap.addr,
                "curproc" => 0xffff_ffff,
                "curthread" => 0xffff_fffe,
                kind => match make_object(ctx, kind) {
                    Some(h) => {
                        objs.push((kind.to_string(), h));
                        h
                    }
                    None => return vec![format!("{SKIP}can't make a {kind} here")],
                },
            },
        };
        slots.push(v);
    }
    ctx.cpu.regs.esp = STACK;
    push_call(ctx, &slots);
    let esp0 = ctx.cpu.regs.esp;
    crate::kernel32::set_last_error(SENTINEL);
    let fpu_depth = (8 - ctx.cpu.fpu.st_top);
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(ctx)));
    if let Err(e) = r {
        let msg = e
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        return vec![format!("panicked: {msg}")];
    }
    let kind = call.get("ret").str();
    let st0 = if kind == "f64" && (8 - ctx.cpu.fpu.st_top) > fpu_depth {
        let v = *ctx.cpu.fpu.st0();
        ctx.cpu.fpu.pop();
        Some(v.to_bits())
    } else {
        None
    };
    let (eax, edx) = (ctx.cpu.regs.eax, ctx.cpu.regs.edx);
    let popped = ctx.cpu.regs.esp.wrapping_sub(esp0).wrapping_sub(4) as i64;
    let got = ret_value(ctx, kind, eax, edx, st0, &l);
    let want = json_ret(wine.get("ret"));
    if kind != "void" && kind != "x" && got != want {
        diffs.push(format!("result {got}, Wine {want} (eax {eax:#x})"));
    }
    if let Some(p) = wine.get("pop").num() {
        if popped != p as i64 {
            diffs.push(format!("popped {popped} bytes of arguments, Wine {p}"));
        }
    }
    // Win32 functions' last error; the CRT's (errno is its error channel) isn't compared.
    if !call.get("fn").str().starts_with("msvcrt!") {
        let err = crate::kernel32::GetLastError(ctx);
        let got = if err == SENTINEL { None } else { Some(err) };
        let want = wine.get("err").num().map(|n| n as u32);
        if got != want {
            diffs.push(format!("last error {got:?}, Wine {want:?}"));
        }
    }
    if (kind == "strp" || kind == "wstrp") && eax != 0 {
        let s = read_str(ctx, eax, kind == "wstrp");
        if s != wine.get("str").str() {
            diffs.push(format!("result string {s}, Wine {}", wine.get("str").str()));
        }
    }
    if let J::Obj(outs) = wine.get("out") {
        for (k, v) in outs {
            let i: usize = k.parse().unwrap();
            let got = hex(&ctx.memory[l.base[i]..][..l.size[i] as usize]);
            if got != v.str() {
                diffs.push(format!("buffer {i}: {got}, Wine {}", v.str()));
            }
        }
    }
    for (kind, h) in objs {
        destroy_object(ctx, &kind, h);
    }
    diffs
}

/// A call the harness couldn't set up (an object kind it can't make): pending, not failing.
const SKIP: &str = "skip: ";
const STR_AT: u32 = 0x7c00;

/// Call a builtin by name with stdcall arguments; eax (None: no such builtin).
fn call_builtin(ctx: &mut Context, key: &str, args: &[u32]) -> Option<u32> {
    let f = builtin(key)?;
    let esp = ctx.cpu.regs.esp;
    ctx.cpu.regs.esp = STACK;
    push_call(ctx, args);
    f(ctx);
    ctx.cpu.regs.esp = esp;
    Some(ctx.cpu.regs.eax)
}

/// The fresh objects the oracle driver makes for a symbolic handle (tools/wtrace/c/oracle.c):
/// a hidden 320x240 STATIC window, the screen's DC, a menu of items 1-3, the black brush.
fn make_object(ctx: &mut Context, kind: &str) -> Option<u32> {
    let h = match kind {
        "hwnd" => {
            ctx.memory
                .write::<[u8; 16]>(STR_AT, *b"STATIC\0wtrace\0\0\0");
            call_builtin(
                ctx,
                "user32!CreateWindowExA",
                &[
                    0,
                    STR_AT,
                    STR_AT + 7,
                    0x00CF_0000,
                    0,
                    0,
                    320,
                    240,
                    0,
                    0,
                    0,
                    0,
                ],
            )?
        }
        "hdc" => call_builtin(ctx, "user32!GetDC", &[0])?,
        "hmenu" => {
            let m = call_builtin(ctx, "user32!CreateMenu", &[])?;
            for (id, c) in [(1u32, b'a'), (2, b'b'), (3, b'c')] {
                ctx.memory.write::<[u8; 2]>(STR_AT + 0x20, [c, 0]);
                call_builtin(ctx, "user32!AppendMenuA", &[m, 0, id, STR_AT + 0x20])?;
            }
            m
        }
        "hbrush" => call_builtin(ctx, "gdi32!GetStockObject", &[4])?,
        _ => return None,
    };
    (h != 0).then_some(h)
}

fn destroy_object(ctx: &mut Context, kind: &str, h: u32) {
    let _ = match kind {
        "hwnd" => call_builtin(ctx, "user32!DestroyWindow", &[h]),
        "hdc" => call_builtin(ctx, "user32!ReleaseDC", &[0, h]),
        "hmenu" => call_builtin(ctx, "user32!DestroyMenu", &[h]),
        _ => None,
    };
}

fn shape(call: &J) -> String {
    let slots: Vec<String> = call
        .get("slots")
        .arr()
        .iter()
        .map(|s| {
            let s = s.arr();
            match s[0].str() {
                "u" => format!("0x{}", s[1].str().trim_start_matches('0')),
                "b" => {
                    let b = &call.get("bufs").arr()[s[1].num().unwrap() as usize];
                    let init = b.get("init").str();
                    if init.is_empty() {
                        format!("buf[{}]", b.get("size").num().unwrap())
                    } else {
                        format!("\"{}\"", init.get(..48).unwrap_or(init))
                    }
                }
                _ => s[1].str().to_string(),
            }
        })
        .collect();
    format!("{}({})", call.get("fn").str(), slots.join(", "))
}

fn run_fixture(dll: &str, text: &str) {
    let doc = parse_json(text);
    let mut ctx = context();
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    let mut failures: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut pending = std::collections::BTreeSet::new();
    let mut ran = 0;
    for call in doc.get("calls").arr() {
        let name = call.get("fn").str();
        let Some(f) = builtin(name) else {
            pending.insert(name.to_string());
            continue;
        };
        ran += 1;
        let d = replay(&mut ctx, call, f);
        if let Some(why) = d.first().and_then(|d| d.strip_prefix(SKIP)) {
            ran -= 1;
            pending.insert(format!("{name} ({why})"));
            continue;
        }
        if !d.is_empty() {
            failures.entry(name.to_string()).or_default().push(format!(
                "{}: {}",
                shape(call),
                d.join("; ")
            ));
        }
    }
    println!(
        "wtrace {dll}: {ran} calls replayed, {} functions failing, pending (not implemented): {:?}",
        failures.len(),
        pending
    );
    let mut msg = String::new();
    for (name, d) in &failures {
        if KNOWN.iter().any(|(k, _)| k == name) {
            continue;
        }
        msg += &format!(
            "{name} differs from Wine ({}):\n  {}\n",
            doc.get("oracle").str(),
            d.join("\n  ")
        );
    }
    for (name, issue) in KNOWN {
        if name.split('!').next() == Some(dll)
            && builtin(name).is_some()
            && !failures.contains_key(*name)
        {
            msg += &format!("{name} now matches Wine: take it off KNOWN (issue {issue})\n");
        }
    }
    assert!(msg.is_empty(), "{msg}");
}

#[test]
fn msvcrt() {
    in_own_process(concat!(module_path!(), "::msvcrt"), || {
        run_fixture("msvcrt", include_str!("../tests/wtrace/msvcrt.json"))
    });
}

#[test]
fn kernel32() {
    in_own_process(concat!(module_path!(), "::kernel32"), || {
        run_fixture("kernel32", include_str!("../tests/wtrace/kernel32.json"))
    });
}

#[test]
fn gdi32() {
    in_own_process(concat!(module_path!(), "::gdi32"), || {
        run_fixture("gdi32", include_str!("../tests/wtrace/gdi32.json"))
    });
}

#[test]
fn comctl32() {
    in_own_process(concat!(module_path!(), "::comctl32"), || {
        run_fixture("comctl32", include_str!("../tests/wtrace/comctl32.json"))
    });
}

#[test]
fn ole32() {
    in_own_process(concat!(module_path!(), "::ole32"), || {
        run_fixture("ole32", include_str!("../tests/wtrace/ole32.json"))
    });
}

#[test]
fn user32() {
    in_own_process(concat!(module_path!(), "::user32"), || {
        run_fixture("user32", include_str!("../tests/wtrace/user32.json"))
    });
}
