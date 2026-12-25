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

use crate::test_util::{STACK, context, context_with, push_call};
use runtime::Context;
use std::collections::BTreeMap;

/// Divergences from Wine already filed (tests/wtrace/known.txt): one line per difference,
/// "<issue>\t<call>\t<difference>", where <call> is the call's shape and a hash of its exact
/// buffers and slots (call_key) and <difference> is the replay's exact message (expected and
/// actual values both). Only that exact difference on that exact call is excused: a call that
/// now differs in another way fails. An entry that no longer happens (fixed, or its call is gone
/// from the fixtures) doesn't fail the test: it is reported as stale ("wtrace stale KNOWN" lines,
/// and appended to $WTRACE_STALE_OUT when set), and deusex-web's tools/wtrace/stale_known.py takes
/// it off. So a lane that fixes a divergence never has to edit this list.
const KNOWN: &str = include_str!("../tests/wtrace/known.txt");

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

/// The builtins the replay calls by name: winapi_facade's table (every crate's builtins) once its
/// test sets it (set_builtin_table: the d3dx9_33 fixture), else the core's.
static TABLE: std::sync::OnceLock<&'static [(&'static str, runtime::ContFn)]> =
    std::sync::OnceLock::new();

/// Replay with `table` (winapi_facade's BUILTIN_TABLE) instead of the core's.
pub fn set_builtin_table(table: &'static [(&'static str, runtime::ContFn)]) {
    let _ = TABLE.set(table);
}

fn table() -> &'static [(&'static str, runtime::ContFn)] {
    TABLE.get().copied().unwrap_or(crate::BUILTIN_TABLE)
}

/// The builtin for "dll!Name" (or "dll!Interface::Method"). A COM method winapi keeps under
/// another module (IDirectDraw4 lives in d3d6) is found by its "::Interface::Method" suffix.
fn builtin(fn_key: &str) -> Option<runtime::ContFn> {
    let key = fn_key.replace('!', "::");
    if let Ok(i) = table().binary_search_by(|(k, _)| (*k).cmp(key.as_str())) {
        return Some(table()[i].1);
    }
    let method = fn_key.split_once('!')?.1;
    if !method.contains("::") {
        return None;
    }
    let suffix = format!("::{method}");
    let mut hits = table().iter().filter(|(k, _)| k.ends_with(&suffix));
    match (hits.next(), hits.next()) {
        (Some((_, f)), None) => Some(*f),
        _ => None,
    }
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
        "hfile" => format!("{}", (eax != 0xffff_ffff) as u32),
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
fn replay(ctx: &mut Context, call: &J, f: runtime::ContFn, seq: &mut SeqState) -> Vec<String> {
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
            // A sequence's handles: call i's result, or the dword call i left in its buffer b.
            "r" => seq
                .res
                .get(sl[1].num().unwrap_or(-1.0) as usize)
                .copied()
                .unwrap_or(0),
            "o" => seq
                .outw
                .get(sl[1].num().unwrap_or(-1.0) as usize)
                .and_then(|w| w.get(sl[2].num().unwrap_or(-1.0) as usize))
                .copied()
                .unwrap_or(0),
            _ => match sl[1].str() {
                "regroot" => seq.root,
                "heap" => crate::kernel32::lock().process_heap.addr,
                "curproc" => 0xffff_ffff,
                "curthread" => 0xffff_fffe,
                kind => match make_object(ctx, kind, &mut objs) {
                    Some(h) => h,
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
    ctx.cpu.fpu.to_plain();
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
    ctx.cpu.fpu.to_plain();
    let kind = call.get("ret").str();
    let st0 = if kind == "f64" && (8 - ctx.cpu.fpu.st_top) > fpu_depth {
        let v = *ctx.cpu.fpu.st0();
        ctx.cpu.fpu.pop();
        Some(v.to_bits())
    } else {
        None
    };
    let (eax, edx) = (ctx.cpu.regs.eax, ctx.cpu.regs.edx);
    seq.res.push(eax);
    seq.outw.push(
        l.base
            .iter()
            .zip(&l.size)
            .map(|(&b, &n)| if n >= 4 { ctx.memory.read::<u32>(b) } else { 0 })
            .collect(),
    );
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
    // "x": not part of the function's contract (tools/wtrace protos.NOERR), not compared.
    if !call.get("fn").str().starts_with("msvcrt!") && wine.get("err").str() != "x" {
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
            let mut bytes = ctx.memory[l.base[i]..][..l.size[i] as usize].to_vec();
            apply_mask(&mut bytes, call.get("bufs").arr()[i].get("mask").arr());
            let got = hex(&bytes);
            if got != v.str() {
                diffs.push(format!("buffer {i}: {got}, Wine {}", v.str()));
            }
        }
    }
    for (kind, h) in objs.into_iter().rev() {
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

/// The fresh objects the oracle driver makes for a symbolic handle (tools/wtrace/c/oracle.c and
/// comobj.h): a hidden 320x240 STATIC window, the screen's DC, a menu of items 1-3, the black
/// brush, and COM objects ("obj:<Interface>") with their parents. Everything made goes on `made`,
/// destroyed after the call in reverse order.
fn make_object(ctx: &mut Context, kind: &str, made: &mut Vec<(String, u32)>) -> Option<u32> {
    if let Some(iface) = kind.strip_prefix("obj:") {
        return make_com(ctx, iface, made);
    }
    let h = match kind {
        "hwnd" => make_window(ctx)?,
        "hdc" => call_builtin(ctx, "user32!GetDC", &[0])?,
        "hmenu" => {
            let m = call_builtin(ctx, "user32!CreateMenu", &[])?;
            for (id, c) in [(1u32, b'a'), (2, b'b'), (3, b'c')] {
                ctx.memory.write::<[u8; 2]>(STR_AT + 0x20, [c, 0]);
                call_builtin(ctx, "user32!AppendMenuA", &[m, 0, id, STR_AT + 0x20])?;
            }
            m
        }
        "hbrush" => return call_builtin(ctx, "gdi32!GetStockObject", &[4]).filter(|&h| h != 0),
        _ => return None,
    };
    if h == 0 {
        return None;
    }
    made.push((kind.to_string(), h));
    Some(h)
}

fn make_window(ctx: &mut Context) -> Option<u32> {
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
    )
}

/// Scratch for the COM recipes: out pointers, IIDs and descriptors (past the call arena).
const COM_AT: u32 = 0x7800;
// provenance-begin: wine-data/fact include/ddraw.h IID_IDirectDraw4, IID_IDirectDraw7 (Microsoft-defined GUIDs)
const IID_IDIRECTDRAW4: [u8; 16] =
    *b"\x9a\x50\x59\x9c\xbd\x39\xd1\x11\x8c\x4a\x00\xc0\x4f\xd9\x30\xc5";
const IID_IDIRECTDRAW7: [u8; 16] =
    *b"\xc0\x5e\xe6\x15\x9c\x3b\xd2\x11\xb9\x2f\x00\x60\x97\x97\xea\x5b";
// provenance-end

/// Call a creator whose last useful argument is an out pointer at COM_AT; the object (HRESULT 0
/// and a pointer written), pushed on `made` as `iface`.
fn create(
    ctx: &mut Context,
    key: &str,
    args: &[u32],
    iface: &str,
    made: &mut Vec<(String, u32)>,
) -> Option<u32> {
    ctx.memory.write::<u32>(COM_AT, 0);
    let hr = call_builtin(ctx, key, args)?;
    let o = ctx.memory.read::<u32>(COM_AT);
    if hr != 0 || o == 0 {
        return None;
    }
    made.push((format!("com:{iface}"), o));
    Some(o)
}

fn method(iface: &str, m: &str) -> String {
    let dll = if iface.contains("3D") && iface.ends_with('9') {
        "d3d9"
    } else {
        "ddraw"
    };
    format!("{dll}!{iface}::{m}")
}

fn make_dd(ctx: &mut Context, ver: u32, made: &mut Vec<(String, u32)>) -> Option<u32> {
    let hwnd = make_window(ctx).filter(|&h| h != 0)?;
    made.push(("hwnd".into(), hwnd));
    if ver == 7 {
        ctx.memory
            .write::<[u8; 16]>(COM_AT + 0x10, IID_IDIRECTDRAW7);
        let dd = create(
            ctx,
            "ddraw!DirectDrawCreateEx",
            &[0, COM_AT, COM_AT + 0x10, 0],
            "IDirectDraw7",
            made,
        )?;
        call_builtin(
            ctx,
            &method("IDirectDraw7", "SetCooperativeLevel"),
            &[dd, hwnd, 8],
        )?;
        return Some(dd);
    }
    let dd = create(
        ctx,
        "ddraw!DirectDrawCreate",
        &[0, COM_AT, 0],
        "IDirectDraw",
        made,
    )?;
    call_builtin(
        ctx,
        &method("IDirectDraw", "SetCooperativeLevel"),
        &[dd, hwnd, 8],
    )?;
    if ver == 1 {
        return Some(dd);
    }
    ctx.memory
        .write::<[u8; 16]>(COM_AT + 0x10, IID_IDIRECTDRAW4);
    create(
        ctx,
        &method("IDirectDraw", "QueryInterface"),
        &[dd, COM_AT + 0x10, COM_AT],
        "IDirectDraw4",
        made,
    )
}

fn make_surface(ctx: &mut Context, ver: u32, made: &mut Vec<(String, u32)>) -> Option<u32> {
    let dd = make_dd(ctx, ver, made)?;
    let (size, dd_iface, s_iface) = match ver {
        1 => (108u32, "IDirectDraw", "IDirectDrawSurface"),
        4 => (124, "IDirectDraw4", "IDirectDrawSurface4"),
        _ => (124, "IDirectDraw7", "IDirectDrawSurface7"),
    };
    let desc = COM_AT + 0x40;
    ctx.memory[desc..][..size as usize].fill(0);
    // dwSize, DDSD_CAPS|DDSD_HEIGHT|DDSD_WIDTH, 64x64, OFFSCREENPLAIN|SYSTEMMEMORY at ddsCaps (104)
    ctx.memory.write::<[u32; 4]>(desc, [size, 7, 64, 64]);
    ctx.memory.write::<u32>(desc + 104, 0x40 | 0x800);
    create(
        ctx,
        &method(dd_iface, "CreateSurface"),
        &[dd, desc, COM_AT, 0],
        s_iface,
        made,
    )
}

fn make_d3d9dev(ctx: &mut Context, made: &mut Vec<(String, u32)>) -> Option<u32> {
    let hwnd = make_window(ctx).filter(|&h| h != 0)?;
    made.push(("hwnd".into(), hwnd));
    let d3d = call_builtin(ctx, "d3d9!Direct3DCreate9", &[32]).filter(|&o| o != 0)?;
    made.push(("com:IDirect3D9".into(), d3d));
    let pp = COM_AT + 0x40;
    ctx.memory[pp..][..56].fill(0);
    // 64x64, one back buffer, D3DSWAPEFFECT_DISCARD, the window, windowed
    ctx.memory
        .write::<[u32; 9]>(pp, [64, 64, 0, 1, 0, 0, 1, hwnd, 1]);
    create(
        ctx,
        &method("IDirect3D9", "CreateDevice"),
        &[d3d, 0, 1, hwnd, 0x20, pp, COM_AT],
        "IDirect3DDevice9",
        made,
    )
}

const VS11: [u32; 8] = [
    0xFFFE0101, 0x1F, 0x80000000, 0x900F0000, 1, 0xC00F0000, 0x90E40000, 0xFFFF,
];
const PS11: [u32; 5] = [0xFFFF0101, 1, 0x800F0000, 0x90E40000, 0xFFFF];

/// The objects comobj.h makes, made the same way through our builtins.
fn make_com(ctx: &mut Context, iface: &str, made: &mut Vec<(String, u32)>) -> Option<u32> {
    match iface {
        "IDirectDraw" => return make_dd(ctx, 1, made),
        "IDirectDraw4" => return make_dd(ctx, 4, made),
        "IDirectDraw7" => return make_dd(ctx, 7, made),
        "IDirectDrawSurface" => return make_surface(ctx, 1, made),
        "IDirectDrawSurface4" => return make_surface(ctx, 4, made),
        "IDirectDrawSurface7" => return make_surface(ctx, 7, made),
        "IDirectDrawClipper" => {
            let dd = make_dd(ctx, 1, made)?;
            return create(
                ctx,
                &method("IDirectDraw", "CreateClipper"),
                &[dd, 0, COM_AT, 0],
                iface,
                made,
            );
        }
        "IDirectDrawPalette" => {
            let dd = make_dd(ctx, 1, made)?;
            let entries = COM_AT + 0x100;
            ctx.memory[entries..][..1024].fill(0);
            return create(
                ctx,
                &method("IDirectDraw", "CreatePalette"),
                &[dd, 4 | 0x40, entries, COM_AT, 0],
                iface,
                made,
            );
        }
        "IDirect3D9" => {
            let d3d = call_builtin(ctx, "d3d9!Direct3DCreate9", &[32]).filter(|&o| o != 0)?;
            made.push(("com:IDirect3D9".into(), d3d));
            return Some(d3d);
        }
        _ => {}
    }
    let dev = make_d3d9dev(ctx, made)?;
    let dm = |m: &str| method("IDirect3DDevice9", m);
    match iface {
        "IDirect3DDevice9" => Some(dev),
        "IDirect3DVertexBuffer9" => create(
            ctx,
            &dm("CreateVertexBuffer"),
            &[dev, 64, 0, 0, 1, COM_AT, 0],
            iface,
            made,
        ),
        "IDirect3DIndexBuffer9" => create(
            ctx,
            &dm("CreateIndexBuffer"),
            &[dev, 64, 0, 101, 1, COM_AT, 0],
            iface,
            made,
        ),
        "IDirect3DCubeTexture9" => create(
            ctx,
            &dm("CreateCubeTexture"),
            &[dev, 16, 1, 0, 21, 1, COM_AT, 0],
            iface,
            made,
        ),
        "IDirect3DVolumeTexture9" | "IDirect3DVolume9" => {
            let v = create(
                ctx,
                &dm("CreateVolumeTexture"),
                &[dev, 8, 8, 8, 1, 0, 21, 1, COM_AT, 0],
                "IDirect3DVolumeTexture9",
                made,
            )?;
            if iface == "IDirect3DVolumeTexture9" {
                return Some(v);
            }
            create(
                ctx,
                &method("IDirect3DVolumeTexture9", "GetVolumeLevel"),
                &[v, 0, COM_AT],
                iface,
                made,
            )
        }
        "IDirect3DSurface9" => {
            let t = create(
                ctx,
                &dm("CreateTexture"),
                &[dev, 16, 16, 1, 0, 21, 1, COM_AT, 0],
                "IDirect3DTexture9",
                made,
            )?;
            create(
                ctx,
                &method("IDirect3DTexture9", "GetSurfaceLevel"),
                &[t, 0, COM_AT],
                iface,
                made,
            )
        }
        "IDirect3DQuery9" => create(ctx, &dm("CreateQuery"), &[dev, 8, COM_AT], iface, made),
        "IDirect3DStateBlock9" => {
            create(ctx, &dm("CreateStateBlock"), &[dev, 1, COM_AT], iface, made)
        }
        "IDirect3DSwapChain9" => create(ctx, &dm("GetSwapChain"), &[dev, 0, COM_AT], iface, made),
        "IDirect3DVertexDeclaration9" => {
            let el = COM_AT + 0x100;
            // {0, 0, FLOAT3, 0, POSITION, 0}, D3DDECL_END {0xff, 0, UNUSED(17), 0, 0, 0}
            ctx.memory
                .write::<[u8; 16]>(el, [0, 0, 0, 0, 2, 0, 0, 0, 0xff, 0, 0, 0, 17, 0, 0, 0]);
            create(
                ctx,
                &dm("CreateVertexDeclaration"),
                &[dev, el, COM_AT],
                iface,
                made,
            )
        }
        "IDirect3DVertexShader9" | "IDirect3DPixelShader9" => {
            let code = COM_AT + 0x100;
            let (m, words): (&str, &[u32]) = if iface == "IDirect3DVertexShader9" {
                ("CreateVertexShader", &VS11)
            } else {
                ("CreatePixelShader", &PS11)
            };
            for (i, w) in words.iter().enumerate() {
                ctx.memory.write::<u32>(code + 4 * i as u32, *w);
            }
            create(ctx, &dm(m), &[dev, code, COM_AT], iface, made)
        }
        _ => None,
    }
}

fn destroy_object(ctx: &mut Context, kind: &str, h: u32) {
    let _ = match kind {
        "hwnd" => call_builtin(ctx, "user32!DestroyWindow", &[h]),
        "hdc" => call_builtin(ctx, "user32!ReleaseDC", &[0, h]),
        "hmenu" => call_builtin(ctx, "user32!DestroyMenu", &[h]),
        k => match k.strip_prefix("com:") {
            Some(iface) => call_builtin(ctx, &method(iface, "Release"), &[h]),
            None => None,
        },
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
                "r" => format!("r{}", s[1].num().unwrap_or(-1.0)),
                "o" => format!(
                    "o{}.{}",
                    s[1].num().unwrap_or(-1.0),
                    s[2].num().unwrap_or(-1.0)
                ),
                _ => s[1].str().to_string(),
            }
        })
        .collect();
    format!("{}({})", call.get("fn").str(), slots.join(", "))
}

fn run_fixture(dll: &str, text: &str) {
    let doc = parse_json(text);
    // DirectDraw and Direct3D objects (surfaces, devices) need more guest memory and heap.
    let com = matches!(dll, "ddraw" | "d3d9");
    let mut ctx = if com {
        context_with(0x40_0000)
    } else {
        context()
    };
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = if com {
        crate::heap::Heap::new(0x10_0000, 0x30_0000)
    } else {
        crate::heap::Heap::new(0x9000, 0x6000)
    };
    if com {
        // COM objects' vtables are built from the DLL's exports (com::new_object): give every
        // builtin an address, as a program's layout does. The harness calls methods by name, so
        // these addresses are never jumped to.
        for (i, (key, _)) in table().iter().enumerate() {
            if let Some((module, name)) = key.split_once("::") {
                crate::kernel32::register_export(module, name, 0xF000_0000 + 4 * i as u32);
            }
        }
    }
    let mut ran_calls: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut all_calls = std::collections::BTreeSet::new();
    let mut pending = std::collections::BTreeSet::new();
    let mut ran = 0;
    for call in doc.get("calls").arr() {
        let name = call.get("fn").str();
        let key = call_key(call);
        all_calls.insert(key.clone());
        let Some(f) = builtin(name) else {
            pending.insert(name.to_string());
            continue;
        };
        ran += 1;
        // A panic making the call's objects (a creator that is still todo!) is pending, not a
        // test failure; one in the call itself is caught inside replay().
        let d = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            replay(&mut ctx, call, f, &mut SeqState::default())
        })) {
            Ok(d) => d,
            Err(_) => vec![format!("{SKIP}setting it up panicked")],
        };
        if let Some(why) = d.first().and_then(|d| d.strip_prefix(SKIP)) {
            ran -= 1;
            pending.insert(format!("{name} ({why})"));
            continue;
        }
        ran_calls
            .entry(key)
            .or_default()
            .extend(d.iter().map(|d| compared(d).to_string()));
    }
    require_replayed(dll, ran, &pending);
    let v = judge(KNOWN, dll, &ran_calls, &all_calls);
    println!(
        "wtrace {dll}: {ran} calls replayed, {} differences from Wine ({} known), pending (not implemented): {:?}",
        v.differences, v.known, pending
    );
    report_stale(&v.stale);
    let mut msg = String::new();
    for (key, d) in &v.unexpected {
        msg += &format!(
            "{key} differs from Wine ({}): {d}\n  (once filed, known.txt line: <issue>\t{key}\t{d})\n",
            doc.get("oracle").str()
        );
    }
    assert!(msg.is_empty(), "{msg}");
}

/// A difference as known.txt keeps it: the compared values only. A result's raw eax (shown
/// after it for diagnosis) can be an address that moves when unrelated code changes.
fn compared(d: &str) -> &str {
    d.split_once(" (eax ").map_or(d, |(head, _)| head)
}

// provenance: clean (SeqState, the sequence setup and replay below: wtrace's own harness; no Wine source read)
/// What a sequence's calls left for the later ones: each call's result and the first dword of
/// each of its buffers (an out handle), and the fresh registry key standing for the roots.
#[derive(Default)]
struct SeqState {
    res: Vec<u32>,
    outw: Vec<Vec<u32>>,
    root: u32,
}

/// Byte i of every setup file, and setup values' data (tools/wtrace/seqs.py file_byte and
/// value_data, tools/wtrace/c/oracle.c).
fn file_byte(i: usize) -> u8 {
    ((i * 7 + 3) & 0xff) as u8
}

fn value_data(ty: u32, size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| match ty {
            1 | 2 if i + 1 == size => 0,
            1 | 2 => 0x61 + (i % 26) as u8,
            _ => ((i * 13 + 5) & 0xff) as u8,
        })
        .collect()
}

/// Write a NUL-terminated string into guest memory at `at`; its address.
fn guest_str(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (k, b) in s.bytes().chain([0]).enumerate() {
        ctx.memory.write::<u8>(at + k as u32, b);
    }
    at
}

/// A setup name the oracle recorded as its bytes decoded as Latin-1 (tools/wtrace/seqs.py), back
/// to those bytes, with a NUL, at `at` (an ANSI name for the A functions: "Uvwxy\u{d9}" is the
/// byte 0xD9, not its UTF-8).
fn guest_latin1(ctx: &mut Context, at: u32, s: &str) -> u32 {
    for (k, c) in s.chars().chain(['\0']).enumerate() {
        ctx.memory
            .write::<u8>(at + k as u32, u8::try_from(u32::from(c)).unwrap_or(b'?'));
    }
    at
}

/// A sequence's setup, as the oracle driver makes it: files in a fresh current directory and keys
/// and values under a fresh HKCU\Software\wtrace\s<n> (made through our own advapi32, as the
/// driver makes Wine's through Wine's). None: something couldn't be made (the sequence is pending).
fn seq_setup(ctx: &mut Context, n: usize, setup: &J, base: &std::path::Path) -> Option<u32> {
    let dir = base.join(format!("s{n}"));
    std::fs::create_dir_all(&dir).ok()?;
    // Through kernel32, so a sequence's relative paths use it even after an earlier one's
    // SetCurrentDirectory set kernel32's current directory.
    crate::kernel32::change_dir(&dir).ok()?;
    for f in setup.get("files").arr() {
        let path = dir.join(f.get("name").str());
        if matches!(f.get("dir"), J::Bool(true)) {
            std::fs::create_dir_all(&path).ok()?;
        } else {
            let size = f.get("size").num()? as usize;
            std::fs::write(&path, (0..size).map(file_byte).collect::<Vec<u8>>()).ok()?;
        }
    }
    const KEY_ALL_ACCESS: u32 = 0xf003f;
    let out = 0x7000;
    let sub = guest_str(ctx, 0x6000, &format!("Software\\wtrace\\s{n}"));
    let r = call_builtin(
        ctx,
        "advapi32!RegCreateKeyExA",
        &[0x8000_0001, sub, 0, 0, 0, KEY_ALL_ACCESS, 0, out, 0],
    )?;
    if r != 0 {
        return None;
    }
    let root = ctx.memory.read::<u32>(out);
    let make_key = |ctx: &mut Context, path: &str| -> Option<u32> {
        let p = guest_latin1(ctx, 0x6000, path);
        let r = call_builtin(
            ctx,
            "advapi32!RegCreateKeyExA",
            &[root, p, 0, 0, 0, KEY_ALL_ACCESS, 0, out, 0],
        )?;
        (r == 0).then(|| ctx.memory.read::<u32>(out))
    };
    for k in setup.get("keys").arr() {
        make_key(ctx, k.str())?;
    }
    for v in setup.get("values").arr() {
        let key = make_key(ctx, v.get("key").str())?;
        let name = guest_latin1(ctx, 0x6000, v.get("name").str());
        let ty = v.get("type").num()? as u32;
        let data = value_data(ty, v.get("size").num()? as usize);
        for (k, &b) in data.iter().enumerate() {
            ctx.memory.write::<u8>(0x3000 + k as u32, b);
        }
        let r = call_builtin(
            ctx,
            "advapi32!RegSetValueExA",
            &[key, name, 0, ty, 0x3000, data.len() as u32],
        )?;
        if r != 0 {
            return None;
        }
    }
    Some(root)
}

/// The file/registry sequences (tests/wtrace/seq_<dll>.json): each one's setup, then its calls in
/// order, every call compared with Wine's answer. A sequence with a call we don't implement, or
/// whose setup can't be made, is pending; one whose call faulted on Wine or couldn't run here
/// stops there (the later calls depend on it).
fn run_seq_fixture(dll: &str, text: &str) {
    let doc = parse_json(text);
    let mut ctx = context();
    crate::kernel32::init_state(0x40_0000, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    let base = std::env::temp_dir().join(format!("theseus-wtrace-seq-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let tag = format!("seq:{dll}");
    let mut ran_calls: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut all_calls = std::collections::BTreeSet::new();
    let mut pending = std::collections::BTreeSet::new();
    let (mut ran, mut seqs) = (0, 0);
    for (n, unit) in doc.get("calls").arr().iter().enumerate() {
        let calls = unit.get("calls").arr();
        let keys: Vec<String> = calls
            .iter()
            .enumerate()
            .map(|(i, c)| seq_call_key(unit, c, i))
            .collect();
        all_calls.extend(keys.iter().cloned());
        if let Some(c) = calls.iter().find(|c| builtin(c.get("fn").str()).is_none()) {
            pending.insert(c.get("fn").str().to_string());
            continue;
        }
        let Some(root) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            seq_setup(&mut ctx, n, unit.get("setup"), &base)
        }))
        .ok()
        .flatten() else {
            pending.insert(format!("sequence {n} (its setup can't be made)"));
            continue;
        };
        seqs += 1;
        let mut st = SeqState {
            root,
            ..Default::default()
        };
        for (i, call) in calls.iter().enumerate() {
            let f = builtin(call.get("fn").str()).expect("checked above");
            ran += 1;
            let d = replay(&mut ctx, call, f, &mut st);
            let stop = st.res.len() != i + 1;
            ran_calls
                .entry(keys[i].clone())
                .or_default()
                .extend(d.iter().map(|d| compared(d).to_string()));
            if stop {
                break;
            }
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    require_replayed(&tag, ran, &pending);
    let v = judge(KNOWN, &tag, &ran_calls, &all_calls);
    println!(
        "wtrace {tag}: {seqs} sequences, {ran} calls replayed, {} differences from Wine ({} known), pending: {:?}",
        v.differences, v.known, pending
    );
    report_stale(&v.stale);
    let mut msg = String::new();
    for (key, d) in &v.unexpected {
        msg += &format!(
            "{key} differs from Wine ({}): {d}\n  (once filed, known.txt line: <issue>\t{key}\t{d})\n",
            doc.get("oracle").str()
        );
    }
    assert!(msg.is_empty(), "{msg}");
}

/// A sequence call's identity in known.txt: "seq:" + its shape, a hash of the whole sequence
/// (setup and calls) and its index in it.
fn seq_call_key(unit: &J, call: &J, i: usize) -> String {
    let mut s = String::new();
    canon(unit.get("setup"), &mut s);
    for c in unit.get("calls").arr() {
        canon(c.get("fn"), &mut s);
        canon(c.get("bufs"), &mut s);
        canon(c.get("slots"), &mut s);
    }
    let h = s.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    });
    format!("seq:{}#{h:08x}.{i}", shape(call))
}

/// Zero the bytes that differ between runs or host filesystems, not implementations (times, 8.3
/// names, a directory's size: tools/wtrace protos.MASKS), as tools/wtrace apply_mask zeroed Wine's.
/// [off, n] always; [off, n, at, bits] only when the dword at `at` of this buffer has one of `bits`.
fn apply_mask(bytes: &mut [u8], masks: &[J]) {
    for m in masks {
        let m: Vec<usize> = m
            .arr()
            .iter()
            .map(|x| x.num().unwrap_or(0.0) as usize)
            .collect();
        let (off, n) = (m[0], m[1]);
        if let [_, _, at, bits] = m[..] {
            let word = bytes
                .get(at..at + 4)
                .map_or(0, |w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]));
            if word & bits as u32 == 0 {
                continue;
            }
        }
        for b in bytes.iter_mut().skip(off).take(n) {
            *b = 0;
        }
    }
}

/// A call's identity in known.txt: its shape (readable) and a hash of its exact function,
/// buffers and slots (two calls with the same shorthand stay apart).
fn call_key(call: &J) -> String {
    let mut s = String::new();
    canon(call.get("fn"), &mut s);
    canon(call.get("bufs"), &mut s);
    canon(call.get("slots"), &mut s);
    // FNV-1a, 32 bits
    let h = s.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    });
    format!("{}#{h:08x}", shape(call))
}

fn canon(j: &J, out: &mut String) {
    match j {
        J::Null => out.push_str("null"),
        J::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => out.push_str(&format!("{n}")),
        J::Str(s) => {
            out.push('"');
            out.push_str(s);
            out.push('"');
        }
        J::Arr(v) => {
            out.push('[');
            for x in v {
                canon(x, out);
                out.push(',');
            }
            out.push(']');
        }
        J::Obj(m) => {
            out.push('{');
            for (k, x) in m {
                out.push_str(k);
                out.push(':');
                canon(x, out);
                out.push(',');
            }
            out.push('}');
        }
    }
}

#[derive(Debug, Default, PartialEq)]
struct Verdict {
    /// Differences known.txt doesn't excuse: (call key, difference). These fail the test.
    unexpected: Vec<(String, String)>,
    /// known.txt lines (as written) for this DLL that didn't happen: the call ran and no longer
    /// differs that way, or the call is gone from the fixture. Reported, not failing.
    stale: Vec<String>,
    differences: usize,
    known: usize,
}

/// Compare one fixture's differences (call key -> its differences from Wine, for each call that
/// ran) against the known list. A call that didn't run (not implemented, can't be set up) can't
/// say whether its known differences still happen: they are kept.
fn judge(
    known: &str,
    dll: &str,
    ran: &BTreeMap<String, Vec<String>>,
    all: &std::collections::BTreeSet<String>,
) -> Verdict {
    let mut v = Verdict::default();
    let mut excused = std::collections::BTreeSet::new();
    for line in known.lines() {
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let mut f = line.splitn(3, '\t');
        let (Some(_issue), Some(key), Some(diff)) = (f.next(), f.next(), f.next()) else {
            panic!("known.txt: not \"<issue>\\t<call>\\t<difference>\": {line:?}");
        };
        if key.split('!').next() != Some(dll) {
            continue;
        }
        match ran.get(key) {
            Some(d) if d.iter().any(|x| x == diff) => {
                excused.insert((key.to_string(), diff.to_string()));
            }
            Some(_) => v.stale.push(line.to_string()),
            None if !all.contains(key) => v.stale.push(line.to_string()),
            None => {}
        }
    }
    for (key, ds) in ran {
        for d in ds {
            v.differences += 1;
            if excused.contains(&(key.clone(), d.clone())) {
                v.known += 1;
            } else {
                v.unexpected.push((key.clone(), d.clone()));
            }
        }
    }
    v
}

fn report_stale(stale: &[String]) {
    for line in stale {
        println!("wtrace stale KNOWN: {line}");
    }
    if let (Ok(path), false) = (std::env::var("WTRACE_STALE_OUT"), stale.is_empty()) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .expect("WTRACE_STALE_OUT");
        for line in stale {
            writeln!(f, "{line}").expect("WTRACE_STALE_OUT");
        }
    }
}

/// Fixtures that replay no call today (issue 2341: ddraw's objects can't be made, the others'
/// calls aren't builtins under the fixture's DLL name). Each fails once it replays one (then drop
/// it here); the list only shrinks.
const NOTHING_REPLAYED: &[&str] = &["ddraw", "ole32", "msvcr71", "d3dx9_33"];

/// A fixture that replays no call checks nothing and would pass: every call pending (a builtin
/// table without the DLL, as the core's lost comctl32 to winapi_misc, issue 2339) is a failure.
fn require_replayed(dll: &str, ran: usize, pending: &std::collections::BTreeSet<String>) {
    if NOTHING_REPLAYED.contains(&dll) {
        assert!(
            ran == 0,
            "wtrace {dll}: {ran} calls replayed now: drop it from NOTHING_REPLAYED (issue 2341)"
        );
        return;
    }
    assert!(
        ran > 0,
        "wtrace {dll}: 0 calls replayed, so the fixture checks nothing (pending: {pending:?}); \
         a builtin table without {dll}? (replay it where its crate's builtins are: set_builtin_table)"
    );
}

#[test]
#[should_panic(expected = "0 calls replayed")]
fn zero_replayed_calls_fail() {
    require_replayed("nosuchdll", 0, &["nosuchdll!Nope".to_string()].into());
}

#[test]
#[should_panic(expected = "drop it from NOTHING_REPLAYED")]
fn a_listed_fixture_that_replays_fails() {
    require_replayed("ole32", 1, &Default::default());
}

/// Run a fixture's replay in its own process (the builtins' global state stays per fixture) and
/// pass its stale-KNOWN report on (the child's output is otherwise dropped when it passes).
pub fn replay_test(test: &str, dll: &str, text: &str) {
    replay_test_with(test, || run_fixture(dll, text));
}

fn replay_test_with(test: &str, f: impl FnOnce()) {
    let out = crate::test_util::in_own_process_output(test, f);
    // Straight to stderr: libtest captures println!/eprintln! of a passing test.
    use std::io::Write;
    for line in out
        .lines()
        .filter(|l| l.starts_with("wtrace stale KNOWN: "))
    {
        let _ = writeln!(std::io::stderr(), "{line}");
    }
}

#[test]
fn msvcrt() {
    replay_test(
        concat!(module_path!(), "::msvcrt"),
        "msvcrt",
        include_str!("../tests/wtrace/msvcrt.json"),
    );
}

#[test]
fn kernel32() {
    replay_test(
        concat!(module_path!(), "::kernel32"),
        "kernel32",
        include_str!("../tests/wtrace/kernel32.json"),
    );
}

#[test]
fn gdi32() {
    replay_test(
        concat!(module_path!(), "::gdi32"),
        "gdi32",
        include_str!("../tests/wtrace/gdi32.json"),
    );
}

#[test]
fn ole32() {
    replay_test(
        concat!(module_path!(), "::ole32"),
        "ole32",
        include_str!("../tests/wtrace/ole32.json"),
    );
}

#[test]
fn ddraw() {
    replay_test(
        concat!(module_path!(), "::ddraw"),
        "ddraw",
        include_str!("../tests/wtrace/ddraw.json"),
    );
}

#[test]
fn d3d9() {
    replay_test(
        concat!(module_path!(), "::d3d9"),
        "d3d9",
        include_str!("../tests/wtrace/d3d9.json"),
    );
}

#[test]
fn user32() {
    replay_test(
        concat!(module_path!(), "::user32"),
        "user32",
        include_str!("../tests/wtrace/user32.json"),
    );
}

#[cfg(test)]
mod known_tests {
    use super::*;
    use std::collections::BTreeSet;

    const CALL: &str = "kernel32!F(0x1)#00000001";
    const OTHER: &str = "kernel32!G(0x2)#00000002";

    fn ran(entries: &[(&str, &[&str])]) -> BTreeMap<String, Vec<String>> {
        entries
            .iter()
            .map(|(k, d)| (k.to_string(), d.iter().map(|s| s.to_string()).collect()))
            .collect()
    }

    fn all(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn known_difference_is_excused() {
        let known = format!("0500\t{CALL}\tresult 0, Wine 1\n");
        let v = judge(
            &known,
            "kernel32",
            &ran(&[(CALL, &["result 0, Wine 1"])]),
            &all(&[CALL]),
        );
        assert!(v.unexpected.is_empty() && v.stale.is_empty(), "{v:?}");
        assert_eq!((v.differences, v.known), (1, 1));
    }

    #[test]
    fn fixed_difference_is_stale_not_failing() {
        let line = format!("0500\t{CALL}\tresult 0, Wine 1");
        let known = format!("# comment\n{line}\n");
        // The fix lane made the call match Wine: no differences left.
        let v = judge(&known, "kernel32", &ran(&[(CALL, &[])]), &all(&[CALL]));
        assert!(v.unexpected.is_empty(), "{v:?}");
        assert_eq!(v.stale, vec![line]);
    }

    #[test]
    fn gone_call_is_stale() {
        let line = format!("0500\t{OTHER}\tresult 0, Wine 1");
        let v = judge(&line, "kernel32", &ran(&[(CALL, &[])]), &all(&[CALL]));
        assert_eq!(v.stale, vec![line]);
    }

    #[test]
    fn call_that_did_not_run_keeps_its_entry() {
        let line = format!("0500\t{CALL}\tresult 0, Wine 1");
        let v = judge(&line, "kernel32", &ran(&[]), &all(&[CALL]));
        assert!(v.stale.is_empty() && v.unexpected.is_empty(), "{v:?}");
    }

    #[test]
    fn other_dlls_entries_are_ignored() {
        let line = "0500\tuser32!H(0x1)#00000003\tresult 0, Wine 1";
        let v = judge(line, "kernel32", &ran(&[(CALL, &[])]), &all(&[CALL]));
        assert!(v.stale.is_empty() && v.unexpected.is_empty(), "{v:?}");
    }

    #[test]
    fn new_divergence_on_a_known_call_fails() {
        // Known: result 0 where Wine gives 1. A change makes it 2: another actual value, a new
        // divergence; the known entry must not hide it (and it is stale: that pair is gone).
        let line = format!("0500\t{CALL}\tresult 0, Wine 1");
        let v = judge(
            &line,
            "kernel32",
            &ran(&[(CALL, &["result 2, Wine 1"])]),
            &all(&[CALL]),
        );
        assert_eq!(
            v.unexpected,
            vec![(CALL.to_string(), "result 2, Wine 1".to_string())]
        );
        assert_eq!(v.stale, vec![line]);
    }

    #[test]
    fn known_pair_excuses_only_itself() {
        // Two differences on one call, one known: the other fails.
        let known = format!("0500\t{CALL}\tresult 0, Wine 1");
        let v = judge(
            &known,
            "kernel32",
            &ran(&[(CALL, &["result 0, Wine 1", "last error Some(5), Wine None"])]),
            &all(&[CALL]),
        );
        assert_eq!(
            v.unexpected,
            vec![(
                CALL.to_string(),
                "last error Some(5), Wine None".to_string()
            )]
        );
        // The same difference on another call isn't excused either.
        let v = judge(
            &known,
            "kernel32",
            &ran(&[(OTHER, &["result 0, Wine 1"])]),
            &all(&[CALL, OTHER]),
        );
        assert_eq!(v.unexpected.len(), 1);
    }

    #[test]
    fn compared_drops_the_raw_eax() {
        assert_eq!(
            compared("result 0, Wine 1 (eax 0x1234)"),
            "result 0, Wine 1"
        );
        assert_eq!(
            compared("last error Some(5), Wine None"),
            "last error Some(5), Wine None"
        );
    }

    #[test]
    fn directory_size_is_masked_a_files_is_kept() {
        let masks = parse_json("[[4, 24], [28, 8, 0, 16]]");
        let find_data = |attrs: u32, size: u32| {
            // dwFileAttributes at 0, nFileSizeLow at 32, the rest 0xcc.
            let mut b = attrs.to_le_bytes().to_vec();
            b.extend([0xccu8; 28]);
            b.extend(size.to_le_bytes());
            b.extend([0xccu8; 28]);
            b
        };
        let mut dir = find_data(0x10, 0x1000);
        apply_mask(&mut dir, masks.arr());
        assert_eq!(&dir[28..36], &[0; 8]);
        assert_eq!(&dir[4..28], &[0; 24]);
        let mut file = find_data(0x20, 0x1234);
        apply_mask(&mut file, masks.arr());
        assert_eq!(u32::from_le_bytes(file[32..36].try_into().unwrap()), 0x1234);
        assert_eq!(&file[28..32], &[0xcc; 4]);
    }

    #[test]
    fn call_key_tells_same_shorthand_apart() {
        let a = parse_json(
            r#"{"fn":"kernel32!F","bufs":[{"size":4,"init":"00000000"}],"slots":[["b",0,0]]}"#,
        );
        let b = parse_json(
            r#"{"fn":"kernel32!F","bufs":[{"size":4,"init":"00000001"}],"slots":[["b",0,0]]}"#,
        );
        assert_ne!(call_key(&a), call_key(&b));
        assert_eq!(call_key(&a), call_key(&a.clone()));
        assert!(call_key(&a).starts_with("kernel32!F("));
    }
}

#[test]
fn seq_kernel32() {
    replay_test_with(concat!(module_path!(), "::seq_kernel32"), || {
        run_seq_fixture(
            "kernel32",
            include_str!("../tests/wtrace/seq_kernel32.json"),
        )
    });
}

#[test]
fn seq_advapi32() {
    replay_test_with(concat!(module_path!(), "::seq_advapi32"), || {
        run_seq_fixture(
            "advapi32",
            include_str!("../tests/wtrace/seq_advapi32.json"),
        )
    });
}

#[test]
fn winmm() {
    replay_test(
        concat!(module_path!(), "::winmm"),
        "winmm",
        include_str!("../tests/wtrace/winmm.json"),
    );
}

// d3dx9_33: winapi_facade (src/wtrace_replay.rs), whose table has d3dx9_27's builtins.

#[test]
fn msvcr71() {
    replay_test(
        concat!(module_path!(), "::msvcr71"),
        "msvcr71",
        include_str!("../tests/wtrace/msvcr71.json"),
    );
}
