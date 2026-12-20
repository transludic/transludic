//! tc --report-imports: which system imports of a program (tc --layout) winapi doesn't
//! implement, or only stubs, and whether the program's code can reach them, before running it.
//!
//! Every module of the layout is gathered as its own tc run would gather it (same entry
//! points, the same scan flags), then the blocks of all modules make one program-wide graph:
//! direct jumps and calls, fall-through, recognized jump tables, imports resolved to another
//! module, and code addresses taken in reached code (immediates, and the tables of code
//! pointers a reached instruction points at: vtables, dispatch tables). Reachability comes in
//! four tiers, each a superset of the one before:
//!   1. direct: from the exe's entry, the DLLs' entries and TLS callbacks, through direct
//!      jumps and calls only (and jump tables, and imports from other modules);
//!   2. callback: also through the code addresses that reached code takes (callbacks passed
//!      to the system, vtables a constructor installs, function tables it indexes);
//!   3. export: also from every export of every module (DLLs called by other modules, or
//!      loaded with LoadLibrary and found with GetProcAddress);
//!   4. indirect: also from every code address taken anywhere (data pointers found through
//!      relocations or the memory scan, immediates, --entry-points-file addresses): the
//!      conservative rule for indirect calls, which may reach any of them (applied once some
//!      reached block has an indirect call or jump).
//!
//! Imports are classified with winapi's EXPORT_KINDS (what `#[dllexport]` found in each body,
//! see win32-derive): implemented, stub (todo!/unimplemented!/panic! bodies, `dllexport(stub)`,
//! unimplemented_call!), partial (a stub on some path only), or missing (no builtin: a
//! panicking stub in the program). The report also lists names the code passes to
//! GetProcAddress and the COM interfaces of the factories the program uses.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::fmt::Write as _;

use iced_x86::{FlowControl, Mnemonic, OpKind, Register};

use crate::{BlockType, EntryPoint, Gather, IP, Module, State, layout::Layout};

/// tc --strict-stubs, or TC_STRICT_STUBS set to anything but "" or "0".
pub fn strict_stubs(flag: bool) -> bool {
    flag || std::env::var("TC_STRICT_STUBS").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// Strict stubs: drop the builtins whose whole body is a stub (winapi::stub_exports) from the
/// list of what winapi provides, so they are treated as missing: the program gets a panicking
/// stub naming the import, and GetProcAddress doesn't find it. Returns how many were dropped.
pub fn remove_stubs(have: &mut HashSet<String>) -> usize {
    let before = have.len();
    for (key, _) in winapi::stub_exports() {
        have.remove(key);
    }
    let n = before - have.len();
    log::info!("strict stubs: {n} stub builtins treated as missing");
    n
}

/// Strict stubs for a layout's layer: drop its entries that are winapi's own stub functions
/// under another name (halo.layer's `module version winapi::version`), so that they are
/// missing too. The builtins' numbering is already fixed (Layout::load).
pub fn remove_layer_stubs(layer: &mut crate::layout::Layer) -> usize {
    let modules = layer.modules.clone();
    let before = layer.exports.len();
    layer.exports.retain(|(dll, func, _)| {
        let path = format!("{}::{func}", modules[dll]);
        !path
            .strip_prefix("winapi::")
            .and_then(winapi::export_kind)
            .is_some_and(winapi::stub_kind::is_whole_stub)
    });
    before - layer.exports.len()
}

pub struct Options {
    pub scan_immediates: bool,
    pub scan_memory: bool,
    pub scan_prologues: bool,
    /// What winapi provides ("dll::func"), from --builtins; else winapi's EXPORT_KINDS.
    pub have: Option<HashSet<String>>,
    /// A call profile of a run (THESEUS_CALL_PROFILE: `kind site target count`, hex).
    pub profile: Option<String>,
    /// Output directory: <layout stem>.txt and .json.
    pub out: String,
}

/// How an import is provided.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Class {
    Missing,
    Stub(u8),
    Partial(u8),
    Implemented,
}

impl Class {
    fn name(self) -> &'static str {
        match self {
            Class::Missing => "missing",
            Class::Stub(_) | Class::Partial(_) => "stub",
            Class::Implemented => "implemented",
        }
    }
    fn kind(self) -> &'static str {
        match self {
            Class::Missing => "missing",
            Class::Stub(k) | Class::Partial(k) => winapi::stub_kind::name(k),
            Class::Implemented => "implemented",
        }
    }
    fn reportable(self) -> bool {
        !matches!(self, Class::Implemented)
    }
}

struct Ctx<'a> {
    layout: &'a Layout,
    have: HashSet<String>,
    /// Function names winapi has (any DLL), for the string scan.
    known: HashMap<String, Vec<String>>,
}

impl Ctx<'_> {
    fn class(&self, dll: &str, func: &str) -> Class {
        // A layer's function: its own, or winapi's under another path (halo.layer's
        // `module version winapi::version`), which may be a stub.
        if let Some(path) = self.layout.layer.rust_path(dll, func) {
            return match path.strip_prefix("winapi::").and_then(winapi::export_kind) {
                Some(k) => Self::of_kind(k),
                None => Class::Implemented,
            };
        }
        if winapi::is_extern_export(dll, func) {
            return Class::Implemented;
        }
        let key = format!("{dll}::{}", crate::layout::rust_name(func));
        if !self.have.contains(&key) {
            return Class::Missing;
        }
        Self::of_kind(winapi::export_kind(&key).unwrap_or(0))
    }

    fn of_kind(kind: u8) -> Class {
        match kind {
            0 => Class::Implemented,
            k if winapi::stub_kind::is_whole_stub(k) => Class::Stub(k),
            k => Class::Partial(k),
        }
    }
}

struct Imp {
    dll: String,
    func: String,
    iat: u32,
    addr: u32,
    /// Resolved to another module of the program.
    module: bool,
    data: bool,
    /// In the module's import table (not a dynamic export or COM method slot).
    stat: bool,
}

#[derive(Default)]
struct Blk {
    /// Last instruction's address (a call site).
    last: u32,
    succ: Vec<u32>,
    calls: Vec<u32>,
    /// Code addresses taken: immediates, and tables of code pointers that a reached
    /// instruction points at.
    ptrs: Vec<u32>,
    /// IAT references: (instruction address, import index).
    refs: Vec<(u32, usize)>,
    indirect: bool,
    /// Only `jmp [iat]`: an import thunk.
    thunk: bool,
}

struct Mod {
    stem: String,
    base: u32,
    size: u32,
    entry: u32,
    is_dll: bool,
    exports: Vec<(String, u32)>,
    /// What the exports reach: exported code, and the code pointers in exported data (the
    /// tables of Blood Money's mission DLLs).
    export_seeds: Vec<u32>,
    tls: Vec<u32>,
    blocks: HashMap<u32, Blk>,
    /// Every code address taken anywhere in the module (tier 3 seeds).
    taken: Vec<u32>,
    imports: Vec<Imp>,
    /// GetProcAddress names at call sites: (site, name, and for `call reg` the block and the
    /// register, which must hold GetProcAddress: loaded from its slot in the same function).
    gpa_sites: Vec<GpaSite>,
    /// Blocks loading GetProcAddress's IAT slot into a register.
    gpa_loads: Vec<(u32, Register)>,
    /// Strings in the module that are names of functions winapi has.
    known_strings: BTreeSet<String>,
    /// Identifier-like strings (for factory names).
    strings: HashSet<String>,
    clsids: Vec<&'static str>,
    /// Known interface and class ids in the image (`known_guids`).
    guids: Vec<GuidRef>,
    entries_file: Option<String>,
}

const MAX_TABLE: u32 = 4096;

/// The NUL-terminated identifier at `addr` (letters, digits, `_@?$`), if there is one.
fn ident_at(state: &State, lo: u32, hi: u32, addr: u32) -> Option<String> {
    if addr < lo || addr >= hi {
        return None;
    }
    let mut s = String::new();
    for i in 0..128 {
        let a = addr + i;
        if a >= hi {
            return None;
        }
        let c = state.mem.read::<u8>(a);
        if c == 0 {
            break;
        }
        if !(c.is_ascii_alphanumeric() || b"_@?$".contains(&c)) {
            return None;
        }
        s.push(c as char);
    }
    (s.len() >= 3).then_some(s)
}

/// The known COM interface and class ids (winapi's iids.rs, from Wine's headers), by their
/// first dword: what the GUID scan looks up at each aligned offset.
fn known_guids() -> &'static HashMap<u32, Vec<usize>> {
    static MAP: std::sync::OnceLock<HashMap<u32, Vec<usize>>> = std::sync::OnceLock::new();
    MAP.get_or_init(|| {
        let mut m: HashMap<u32, Vec<usize>> = HashMap::new();
        for (i, (_, g, _)) in winapi::iids::KNOWN.iter().enumerate() {
            m.entry(u32::from_le_bytes([g[0], g[1], g[2], g[3]]))
                .or_default()
                .push(i);
        }
        m
    })
}

/// How winapi provides a known interface or class (`known_guids`): "implemented", "partial"
/// (some methods are stubs: `stub_kind`, IGNORES included), "stub" (every method but
/// IUnknown's is), "missing" (no such interface or class); with (methods, stub methods).
fn guid_status(name: &str) -> (&'static str, usize, usize) {
    if let Some(class) = name.strip_prefix("CLSID_") {
        let made = winapi::ole32::CLASSES.contains(&name);
        let _ = class;
        return (if made { "implemented" } else { "missing" }, 0, 0);
    }
    let iface = name.strip_prefix("IID_").unwrap_or(name);
    if iface == "IUnknown" {
        return ("implemented", 3, 0);
    }
    let r = iface_status(iface);
    // IDirectInput8A: winapi names the interface without its A/W.
    if r.0 == "missing"
        && let Some(bare) = iface.strip_suffix('A').or_else(|| iface.strip_suffix('W'))
    {
        let r = iface_status(bare);
        if r.0 != "missing" {
            return r;
        }
    }
    // An interface winapi hands out as another's object, whose vtable begins with its methods
    // (issue 1140): scored on that prefix.
    if r.0 == "missing"
        && let Some(&(_, dll, by, count)) = SERVED_BY.iter().find(|(i, ..)| *i == iface)
    {
        return prefix_status(dll, by, count);
    }
    r
}

/// Interfaces winapi answers QueryInterface for with an object of another interface whose
/// vtable begins with all of their methods: (interface, the serving object's DLL and
/// interface, the interface's method count with IUnknown's, from dinput.h). A program
/// translated whole gets dinput8.rs's IDirectInputDevice8 for every device (dinput.rs
/// IDirectInputDevice::new), whose QueryInterface lists 2A and 7A. 2W and 7W aren't listed
/// (it would hand the A object out for them): they stay missing.
const SERVED_BY: &[(&str, &str, &str, usize)] = &[
    ("IDirectInputDevice2A", "dinput8", "IDirectInputDevice8", 27),
    ("IDirectInputDevice7A", "dinput8", "IDirectInputDevice8", 29),
];

/// The status of the first `count` methods (IUnknown's included) of `dll`'s `iface`, in vtable
/// order (winapi's DYNAMIC_EXPORTS).
fn prefix_status(dll: &str, iface: &str, count: usize) -> (&'static str, usize, usize) {
    let unknown = |m: &str| matches!(m, "QueryInterface" | "AddRef" | "Release");
    let Some((_, order)) = interfaces(dll).into_iter().find(|(i, _)| i == iface) else {
        return ("missing", 0, 0);
    };
    let own: Vec<&String> = order.iter().filter(|m| !unknown(m)).collect();
    let want = count.saturating_sub(3);
    if own.len() < want {
        return ("missing", 0, 0);
    }
    let bad = own[..want]
        .iter()
        .filter(|m| {
            let key = format!("{dll}::{iface}::{m}");
            winapi::EXPORT_KINDS
                .iter()
                .any(|(k, kind)| *k == key && *kind != 0)
        })
        .count();
    (status_of(want, bad), want, bad)
}

fn status_of(methods: usize, bad: usize) -> &'static str {
    match (methods, bad) {
        (0, _) => "missing",
        (m, b) if b == m => "stub",
        (_, 0) => "implemented",
        _ => "partial",
    }
}

fn iface_status(iface: &str) -> (&'static str, usize, usize) {
    let unknown = |m: &str| matches!(m, "QueryInterface" | "AddRef" | "Release");
    // Each method once: dinput's IDirectInputDevice is both exported (EXPORT_KINDS) and listed
    // in its VTABLES.
    let mut methods: HashMap<&str, bool> = HashMap::new();
    for (key, kind) in winapi::EXPORT_KINDS {
        let mut parts = key.split("::");
        if let (Some(_), Some(i), Some(m), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
            && i == iface
            && !unknown(m)
        {
            *methods.entry(m).or_default() |= *kind != 0;
        }
    }
    for (i, ms) in winapi::dinput::VTABLES.iter() {
        if *i == iface {
            for m in ms.iter().filter(|m| !unknown(m)) {
                methods.entry(m).or_default();
            }
        }
    }
    let bad = methods.values().filter(|&&b| b).count();
    (status_of(methods.len(), bad), methods.len(), bad)
}

/// A known GUID in a module's image: its index in KNOWN, address, and the code addresses that
/// hold its address (an instruction's immediate or displacement: `push offset IID_x`).
struct GuidRef {
    known: usize,
    addr: u32,
    sites: Vec<u32>,
    /// Sites in the program's own QueryInterface (`own_qi`): the program implements the
    /// interface, it doesn't ask for it.
    own: Vec<u32>,
}

/// Whether the code at `ofs` (an IID's address) compares the IID as a QueryInterface does:
/// `repe cmpsd` right after it and E_NOINTERFACE soon after (Blood Money's own
/// ID3DXEffectStateManager, which it hands to D3DX).
fn own_qi(text: &[u8], ofs: usize) -> bool {
    let near = |len: usize, pat: &[u8]| {
        text[ofs..text.len().min(ofs + len)]
            .windows(pat.len())
            .any(|w| w == pat)
    };
    near(24, &[0xf3, 0xa7]) && near(64, &[0x02, 0x40, 0x00, 0x80])
}

/// The places in the code section `text` (at `start`) that refer to a GUID whose address is
/// in `at` (address -> index): (site, index, whether it is the program's own QueryInterface,
/// own_qi). A reference is an operand of a decoded instruction (`push offset IID_x`, `mov
/// eax, offset`, `[IID_x]`), at the instruction's address; or a word at any offset in bytes
/// no decoded instruction covers (undecoded code, data in the code section). Bytes that merely spell the address
/// across instructions aren't one (issue 1139: Thief's CRT `mov edx,[esp+10h]; mov bl,[ebp]`
/// spelled CLSID_DirectInput's).
fn guid_sites<'a>(
    text: &[u8],
    start: u32,
    instrs: impl Iterator<Item = &'a iced_x86::Instruction>,
    at: &HashMap<u32, usize>,
) -> Vec<(u32, usize, bool)> {
    let mut covered = vec![false; text.len()];
    let mut out = Vec::new();
    for x in instrs {
        let Some(ofs) = x.ip32().checked_sub(start).map(|o| o as usize) else {
            continue;
        };
        if ofs >= text.len() {
            continue;
        }
        let end = (ofs + x.len()).min(text.len());
        covered[ofs..end].fill(true);
        let mut vals = Vec::new();
        if (0..x.op_count()).any(|k| x.op_kind(k) == OpKind::Memory) {
            vals.push(x.memory_displacement32());
        }
        for k in 0..x.op_count() {
            if matches!(x.op_kind(k), OpKind::Immediate32 | OpKind::Immediate32to64) {
                vals.push(x.immediate32());
            }
        }
        for v in vals {
            if let Some(&i) = at.get(&v) {
                // own_qi's windows start at the operand, as the byte scan's did.
                let opnd = text[ofs..end]
                    .windows(4)
                    .position(|w| w == v.to_le_bytes())
                    .map_or(ofs, |p| ofs + p);
                out.push((x.ip32(), i, own_qi(text, opnd)));
            }
        }
    }
    // Bytes no decoded instruction covers (code gather didn't reach, data in the code
    // section): every offset, as the byte scan was; their sites have no block, so no tier.
    for ofs in 0..text.len().saturating_sub(3) {
        if covered[ofs..ofs + 4].iter().any(|&c| c) {
            continue;
        }
        let v = u32::from_le_bytes([text[ofs], text[ofs + 1], text[ofs + 2], text[ofs + 3]]);
        if let Some(&i) = at.get(&v) {
            out.push((start + ofs as u32, i, own_qi(text, ofs)));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// COM factories: (DLL the program gets it from, factory function or class id, winapi DLL of
/// the interfaces it hands out).
const FACTORIES: &[(&str, &str, &str)] = &[
    ("d3d9", "Direct3DCreate9", "d3d9"),
    ("ddraw", "DirectDrawCreate", "ddraw"),
    ("ddraw", "DirectDrawCreateEx", "ddraw"),
    ("ddraw", "CLSID_DirectDraw", "ddraw"),
    ("ddraw", "CLSID_DirectDraw7", "ddraw"),
    ("dsound", "DirectSoundCreate", "dsound"),
    ("dsound", "CLSID_DirectSound", "dsound"),
    ("dsound", "DirectSoundCreate8", "dsound8"),
    ("dsound", "CLSID_DirectSound8", "dsound8"),
    ("dinput8", "DirectInput8Create", "dinput8"),
    ("dinput8", "CLSID_DirectInput8", "dinput8"),
    ("dinput", "DirectInputCreateA", "dinput"),
    ("dinput", "DirectInputCreateW", "dinput"),
    ("dinput", "DirectInputCreateEx", "dinput7"),
    // With the "dynamic dinput7" opt-in, DirectInputCreateA hands out dinput7's object too
    // (only counted for layouts that opt in, below).
    ("dinput", "DirectInputCreateA", "dinput7"),
    ("dinput", "CLSID_DirectInput", "dinput"),
    ("d3dx9_27", "D3DXCreateEffect", "d3dx9_27"),
    ("d3dx9_27", "D3DXCreateEffectFromFileA", "d3dx9_27"),
    ("d3dx9_27", "D3DXCreateEffectFromResourceA", "d3dx9_27"),
    ("d3dx9_27", "D3DXCreateEffectCompiler", "d3dx9_27"),
    ("d3dx9_27", "D3DXCreateBuffer", "d3dx9_27"),
];

/// The COM interfaces winapi implements for a DLL: (interface, methods in vtable order).
fn interfaces(dll: &str) -> Vec<(String, Vec<String>)> {
    interfaces_owned(dll)
        .into_iter()
        .map(|(iface, _, methods)| (iface, methods))
        .collect()
}

/// `dll`'s interfaces as `interfaces`, each with the DLL whose exports hold its methods (the
/// key prefix of its EXPORT_KINDS rows): dinput7's object makes DirectInput 8's devices, whose
/// methods are dinput8's (review of dinput7-fixes cb086865: classified as dinput7's, every
/// device method was reported missing).
fn interfaces_owned(dll: &str) -> Vec<(String, &'static str, Vec<String>)> {
    let mut out: Vec<(String, &'static str, Vec<String>)> = Vec::new();
    let mut add = |iface: &str, owner: &'static str, method: &str| match out
        .iter_mut()
        .find(|(i, o, _)| i == iface && *o == owner)
    {
        Some((_, _, v)) => v.push(method.to_string()),
        None => out.push((iface.to_string(), owner, vec![method.to_string()])),
    };
    for (d, funcs) in winapi::DYNAMIC_EXPORTS {
        // dinput7's object makes DirectInput 8's devices (IDirectInputDevice8, under "dinput8").
        let devices_of_dinput7 = dll == "dinput7" && *d == "dinput8";
        if *d != dll && !devices_of_dinput7 {
            continue;
        }
        for f in funcs.iter() {
            if let Some((iface, method)) = f.split_once("::") {
                if devices_of_dinput7 && iface != "IDirectInputDevice8" {
                    continue;
                }
                add(iface, d, method);
            }
        }
    }
    if dll == "dinput" {
        for (iface, methods) in winapi::dinput::VTABLES.iter() {
            for m in methods.iter() {
                add(iface, "dinput", m);
            }
        }
    }
    out
}

/// Whether a layout's DirectInputCreateA hands out dinput7's object, as winapi's
/// dinput7::opted_in at run time: dinput7's methods and dinput8's device methods both have
/// addresses ("dynamic dinput7" and "dynamic dinput8"; review of dinput7-fixes cb086865).
fn dinput7_opted_in(dynamic: &[String]) -> bool {
    ["dinput7", "dinput8"]
        .iter()
        .all(|d| dynamic.iter().any(|x| x == d))
}

/// The file name translate_program.sh gives a module's entries file: `<stem>.entries` beside
/// the layout (lowercase, dots and dashes as _).
fn entries_path(layout_path: &str, file: &str) -> std::path::PathBuf {
    let name = std::path::Path::new(file)
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
    let stem: String = stem
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == '.' || c == '-' { '_' } else { c })
        .collect();
    std::path::Path::new(layout_path)
        .parent()
        .unwrap_or(std::path::Path::new("."))
        .join(format!("{stem}.entries"))
}

/// The values a block pushes, as far as they are known, to read GetProcAddress's name argument
/// (pushed first of its two). A `push reg` pushes the constant last moved into it, else 0.
#[derive(Default)]
struct PushTrack {
    pushes: Vec<u32>,
    consts: HashMap<Register, u32>,
}

impl PushTrack {
    /// One instruction; `callee` is the import a `call [IAT slot]` goes through.
    fn step(&mut self, x: &iced_x86::Instruction, callee: Option<(&str, &str)>) {
        match x.mnemonic() {
            Mnemonic::Push if x.op0_kind() == OpKind::Immediate32 => {
                self.pushes.push(x.immediate32())
            }
            Mnemonic::Push if x.op0_kind() == OpKind::Immediate8to32 => {
                self.pushes.push(x.immediate8to32() as u32)
            }
            Mnemonic::Push if x.op0_kind() == OpKind::Register => self
                .pushes
                .push(self.consts.get(&x.op0_register()).copied().unwrap_or(0)),
            Mnemonic::Push => self.pushes.push(0),
            Mnemonic::Mov
                if x.op0_kind() == OpKind::Register && x.op1_kind() == OpKind::Immediate32 =>
            {
                self.consts.insert(x.op0_register(), x.immediate32());
            }
            Mnemonic::Mov | Mnemonic::Lea if x.op0_kind() == OpKind::Register => {
                self.consts.remove(&x.op0_register());
            }
            _ => {}
        }
        // A call in the block takes its own arguments off the stack: `push name; push "kernel32";
        // call [GetModuleHandleA]; push eax; call [GetProcAddress]` (issue 2162). Only calls whose
        // stack effect is known pop; the others leave the pushes as they were.
        if matches!(
            x.flow_control(),
            FlowControl::Call | FlowControl::IndirectCall
        ) && let Some((dll, func)) = callee
        {
            let n = stdcall_pops(dll, func);
            self.pushes.truncate(self.pushes.len().saturating_sub(n));
        }
    }

    /// GetProcAddress's name: the second-to-last push.
    fn gpa_name(&self) -> Option<u32> {
        let n = self.pushes.len().checked_sub(2)?;
        self.pushes.get(n).copied()
    }

    fn clear(&mut self) {
        self.pushes.clear();
    }
}

/// How many pushed arguments a stdcall import between a GetProcAddress call's pushes takes off
/// the stack: the one-argument module getters that yield its hModule. 0 for any other.
fn stdcall_pops(dll: &str, func: &str) -> usize {
    match (dll, func) {
        ("kernel32", "GetModuleHandleA" | "GetModuleHandleW" | "LoadLibraryA" | "LoadLibraryW") => {
            1
        }
        _ => 0,
    }
}

/// A GetProcAddress call site: (call address, the name or "ordinal<n>", the block and register
/// it calls through when that is a register loaded from GetProcAddress's IAT slot).
type GpaSite = (u32, String, Option<(u32, Register)>);

/// What a module's GetProcAddress call sites are read with: its IAT slots and imports, which of
/// them is GetProcAddress, and the registers loaded from its slot anywhere in the module.
struct GpaScan<'a> {
    iat: &'a HashMap<u32, usize>,
    imports: &'a [Imp],
    gpa: &'a HashSet<usize>,
    gpa_regs: &'a HashSet<Register>,
}

impl GpaScan<'_> {
    /// The import a `call [IAT slot]` or another instruction's memory operand names.
    fn import_at(&self, x: &iced_x86::Instruction) -> Option<(&str, &str)> {
        abs_mem(x)
            .and_then(|a| self.iat.get(&a))
            .and_then(|&k| self.imports.get(k))
            .map(|i| (i.dll.as_str(), i.func.as_str()))
    }

    /// The GetProcAddress calls in the block at `block` and the names they look up, read from
    /// the block's pushes (`name_at` reads a pushed name's string).
    fn sites<'i>(
        &self,
        block: u32,
        code: impl IntoIterator<Item = &'i iced_x86::Instruction>,
        name_at: impl Fn(u32) -> Option<String>,
    ) -> Vec<GpaSite> {
        let mut sites = Vec::new();
        let mut pushes = PushTrack::default();
        for x in code {
            let indirect_call = x.flow_control() == FlowControl::IndirectCall;
            let via_slot = indirect_call
                && abs_mem(x)
                    .is_some_and(|a| self.iat.get(&a).is_some_and(|k| self.gpa.contains(k)));
            let via_reg = (indirect_call
                && x.op0_kind() == OpKind::Register
                && self.gpa_regs.contains(&x.op0_register()))
            .then(|| (block, x.op0_register()));
            // GetProcAddress(hModule, lpProcName): the name is pushed first.
            pushes.step(x, self.import_at(x));
            if via_slot || via_reg.is_some() {
                if let Some(name) = pushes.gpa_name() {
                    if let Some(s) = name_at(name) {
                        sites.push((x.ip32(), s, via_reg));
                    } else if name != 0 && name < 0x10000 {
                        sites.push((x.ip32(), format!("ordinal{name}"), via_reg));
                    }
                }
                pushes.clear();
            }
        }
        sites
    }
}

/// The absolute address an instruction's memory operand names, if it has one without base or
/// index register (or RIP-relative).
fn abs_mem(i: &iced_x86::Instruction) -> Option<u32> {
    if !(0..i.op_count()).any(|k| i.op_kind(k) == OpKind::Memory) {
        return None;
    }
    if i.is_ip_rel_memory_operand() {
        return Some(i.ip_rel_memory_address() as u32);
    }
    (i.memory_base() == Register::None && i.memory_index() == Register::None)
        .then(|| i.memory_displacement32())
}

/// A memory operand's displacement when it indexes a table (`[table + reg*4]`).
fn table_mem(i: &iced_x86::Instruction) -> Option<u32> {
    if !(0..i.op_count()).any(|k| i.op_kind(k) == OpKind::Memory) {
        return None;
    }
    (i.memory_base() == Register::None
        && i.memory_index() != Register::None
        && i.memory_index_scale() == 4)
        .then(|| i.memory_displacement32())
}

/// Gather one module of the layout and summarize it.
fn summarize(layout_path: &str, index: usize, opts: &Options, ctx: &Ctx) -> anyhow::Result<Mod> {
    let layout = Layout::load(layout_path)?;
    let lm = &layout.modules[index];
    let (stem, base, size, file) = (lm.stem.clone(), lm.base, lm.size, lm.file.clone());
    let buf = std::fs::read(&file)?;
    let exe::Parse::PE(pe) = exe::parse(&buf)? else {
        anyhow::bail!("{file}: not a PE file");
    };
    let tls_dir = pe
        .get_data_directory(exe::pe::IMAGE_DIRECTORY_ENTRY::TLS)
        .map(|d| d.VirtualAddress);
    let mut state = State::default();
    state.layout = Some((layout, index));
    state.module = crate::exe::load_exe_at(&mut state.mem, buf, None, Some(base))?;
    state.apply_layout()?;
    state.init_imports(None);

    let Module::Windows(m) = &state.module else {
        anyhow::bail!("{file}: not a Windows module");
    };
    let mut entry_points = vec![];
    let entries = entries_path(layout_path, &file);
    let mut entries_file = None;
    let mut forced = Vec::new();
    if let Ok(text) = std::fs::read_to_string(&entries) {
        entries_file = Some(entries.to_string_lossy().to_string());
        for line in text.lines().map(str::trim) {
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Ok(a) = u32::from_str_radix(line.trim_start_matches("0x"), 16) {
                entry_points.push(EntryPoint::Single(IP::Flat(a)));
                forced.push(a);
            }
        }
    }
    entry_points.extend(m.exports.iter().map(|&a| EntryPoint::Single(IP::Flat(a))));
    entry_points.extend(
        m.reloc_entries
            .iter()
            .map(|&a| EntryPoint::Single(IP::Flat(a))),
    );
    entry_points.extend(
        m.func_starts
            .iter()
            .map(|&a| EntryPoint::Single(IP::Flat(a))),
    );
    let candidates = m.reloc_pointers.clone();
    let code = m.code_memory.clone();
    let is_dll = m.is_dll;
    let entry = m.entry_point;
    let mut taken: Vec<u32> = m.reloc_entries.clone();
    taken.extend(m.reloc_pointers.iter().copied());
    taken.extend(forced);
    let image_end = base + size;
    let imports: Vec<Imp> = m
        .imports
        .iter()
        .map(|i| Imp {
            dll: i.dll.clone(),
            func: i.func.clone(),
            iat: i.iat_addr,
            addr: i.addr,
            module: i.module,
            data: i.data,
            stat: (base..image_end).contains(&i.iat_addr),
        })
        .collect();
    state.gather(Gather {
        scan_immediates: opts.scan_immediates,
        scan_memory: opts.scan_memory,
        scan_prologues: opts.scan_prologues,
        entry_points,
        candidates,
    });

    let starts: HashSet<u32> = state
        .blocks
        .iter()
        .filter(|(_, b)| matches!(b.ty, BlockType::Instrs(_)))
        .map(|(&a, _)| a)
        .collect();
    let iat: HashMap<u32, usize> = imports
        .iter()
        .enumerate()
        .map(|(k, i)| (i.iat, k))
        .collect();
    let gpa: HashSet<usize> = imports
        .iter()
        .enumerate()
        .filter(|(_, i)| i.dll == "kernel32" && i.func == "GetProcAddress")
        .map(|(k, _)| k)
        .collect();
    let in_data = |a: u32| (base..image_end).contains(&a) && !code.contains(&a);
    // A table of code pointers at `a` (a vtable, a dispatch table): its entries.
    let table = |a: u32| -> Vec<u32> {
        let mut v = Vec::new();
        let mut p = a;
        while v.len() < MAX_TABLE as usize && p + 4 <= image_end {
            let x = state.mem.read::<u32>(p);
            if !starts.contains(&x) {
                break;
            }
            v.push(x);
            p += 4;
        }
        v
    };

    // Registers loaded from GetProcAddress's IAT slot anywhere: `call esi` with esi from
    // `mov esi, [GetProcAddress]` (MSVC hoists the load out of the function's calls).
    let mut gpa_regs: HashSet<Register> = HashSet::new();
    let mut gpa_loads = Vec::new();
    for (&baddr, b) in &state.blocks {
        let BlockType::Instrs(is) = &b.ty else {
            continue;
        };
        for i in is {
            let x = &i.iced;
            if x.mnemonic() == Mnemonic::Mov
                && x.op0_kind() == OpKind::Register
                && abs_mem(x).is_some_and(|a| iat.get(&a).is_some_and(|k| gpa.contains(k)))
            {
                gpa_regs.insert(x.op0_register());
                gpa_loads.push((baddr, x.op0_register()));
            }
        }
    }

    let gpa_scan = GpaScan {
        iat: &iat,
        imports: &imports,
        gpa: &gpa,
        gpa_regs: &gpa_regs,
    };
    let mut blocks = HashMap::new();
    let mut gpa_sites = Vec::new();
    for (&addr, b) in &state.blocks {
        let BlockType::Instrs(is) = &b.ty else {
            continue;
        };
        let mut blk = Blk::default();
        gpa_sites.extend(gpa_scan.sites(addr, is.iter().map(|i| &i.iced), |a| {
            ident_at(&state, base, image_end, a)
        }));
        for i in is {
            let x = &i.iced;
            let ip = x.ip32();
            let mem = abs_mem(x);
            if let Some(a) = mem {
                if let Some(&k) = iat.get(&a) {
                    blk.refs.push((ip, k));
                } else if in_data(a) {
                    blk.ptrs.extend(table(a));
                }
            }
            if let Some(a) = table_mem(x)
                && in_data(a)
            {
                blk.ptrs.extend(table(a));
            }
            for k in 0..x.op_count() {
                if matches!(x.op_kind(k), OpKind::Immediate32 | OpKind::Immediate32to64) {
                    let v = x.immediate32();
                    if starts.contains(&v) {
                        blk.ptrs.push(v);
                    } else if in_data(v) {
                        blk.ptrs.extend(table(v));
                    }
                }
            }
        }
        let last = is.last().unwrap();
        let x = &last.iced;
        blk.last = x.ip32();
        let next = x.next_ip32();
        let iat_target = abs_mem(x).is_some_and(|a| iat.contains_key(&a));
        match x.flow_control() {
            FlowControl::Next | FlowControl::Interrupt => blk.succ.push(next),
            FlowControl::UnconditionalBranch => {
                if matches!(x.op0_kind(), OpKind::NearBranch32 | OpKind::NearBranch64) {
                    blk.succ.push(x.near_branch_target() as u32);
                }
            }
            FlowControl::ConditionalBranch => {
                blk.succ.push(x.near_branch_target() as u32);
                blk.succ.push(next);
            }
            FlowControl::Call => {
                blk.calls.push(x.near_branch_target() as u32);
                blk.succ.push(next);
            }
            FlowControl::IndirectCall => {
                if !iat_target {
                    blk.indirect = true;
                }
                blk.succ.push(next);
            }
            FlowControl::IndirectBranch => {
                if let Some(t) = state.jump_targets.get(&x.ip32()) {
                    blk.succ.extend(t.iter().copied());
                } else if iat_target {
                    blk.thunk = is.len() == 1;
                } else {
                    blk.indirect = true;
                }
            }
            _ => {}
        }
        blk.succ.retain(|a| starts.contains(a));
        blk.calls.retain(|a| starts.contains(a));
        blk.ptrs.sort_unstable();
        blk.ptrs.dedup();
        taken.extend(blk.ptrs.iter().copied());
        blocks.insert(addr, blk);
    }

    // Data pointers to code anywhere in the module's image (what --scan-memory finds).
    let mut known_strings = BTreeSet::new();
    let mut strings = HashSet::new();
    let mut clsids_found = Vec::new();
    let mut guids: Vec<GuidRef> = Vec::new();
    let known = known_guids();
    for map in state.mem.mappings.vec().iter() {
        // Known GUIDs, at 4-aligned addresses (data the compiler aligns), code sections too.
        if map.addr >= base && map.addr < image_end {
            let data = state.mem.slice(map.addr, map.size);
            let mut ofs = 0;
            while ofs + 16 <= data.len() {
                let d1 =
                    u32::from_le_bytes([data[ofs], data[ofs + 1], data[ofs + 2], data[ofs + 3]]);
                if let Some(cands) = known.get(&d1) {
                    for &k in cands {
                        let (name, g, _) = &winapi::iids::KNOWN[k];
                        if data[ofs..ofs + 16] == g[..] {
                            if name.starts_with("CLSID_") && !clsids_found.contains(name) {
                                clsids_found.push(*name);
                            }
                            guids.push(GuidRef {
                                known: k,
                                addr: map.addr + ofs as u32,
                                sites: Vec::new(),
                                own: Vec::new(),
                            });
                        }
                    }
                }
                ofs += 4;
            }
        }
        if map.addr < base || map.addr >= image_end || map.addr == code.start {
            continue;
        }
        let data = state.mem.slice(map.addr, map.size);
        for ofs in 0..data.len().saturating_sub(4) {
            let v = u32::from_le_bytes([data[ofs], data[ofs + 1], data[ofs + 2], data[ofs + 3]]);
            if starts.contains(&v) {
                taken.push(v);
            }
        }
        // Strings: NUL-terminated identifiers.
        let mut s = 0;
        while s < data.len() {
            let mut e = s;
            while e < data.len() && (data[e].is_ascii_alphanumeric() || data[e] == b'_') {
                e += 1;
            }
            if e > s + 2 && e < data.len() && data[e] == 0 && (s == 0 || data[s - 1] == 0) {
                let w = String::from_utf8_lossy(&data[s..e]).to_string();
                if ctx.known.contains_key(&w) {
                    known_strings.insert(w.clone());
                }
                strings.insert(w);
            }
            s = e + 1;
        }
    }
    // Code holding a GUID's address: decoded instructions' operands, and words of data in
    // the code section (the block's reach decides).
    if !guids.is_empty() {
        let at: HashMap<u32, usize> = guids.iter().enumerate().map(|(i, g)| (g.addr, i)).collect();
        let text = state.mem.slice(code.start, code.end - code.start);
        let instrs = state.blocks.values().flat_map(|b| match &b.ty {
            BlockType::Instrs(is) => is.as_slice(),
            _ => &[],
        });
        for (site, i, own) in guid_sites(text, code.start, instrs.map(|i| &i.iced), &at) {
            if guids[i].sites.len() < 64 {
                if own {
                    guids[i].own.push(site);
                } else {
                    guids[i].sites.push(site);
                }
            }
        }
    }
    // Targets of recognized jump tables are reached through their `jmp` (an edge): as seeds
    // they would enter unreached functions in the middle (a switch case of statically linked
    // MFC in Blood Money's ENCVAG.DLL made its CDC drawing code reachable).
    let cases: HashSet<u32> = state.jump_targets.values().flatten().copied().collect();
    taken.retain(|a| starts.contains(a) && !cases.contains(a));
    taken.sort_unstable();
    taken.dedup();

    // TLS callbacks: the directory's AddressOfCallBacks (a VA, relocated) lists them.
    let mut tls = Vec::new();
    if let Some(rva) = tls_dir {
        let mut p = state.mem.read::<u32>(base + rva + 12);
        while (base..image_end).contains(&p) {
            let cb = state.mem.read::<u32>(p);
            if cb == 0 {
                break;
            }
            tls.push(cb);
            p += 4;
        }
    }

    let (layout, _) = state.layout.as_ref().unwrap();
    let mut exports: Vec<(String, u32)> = layout.modules[index]
        .exports
        .iter()
        .map(|(n, &a)| (n.clone(), a))
        .collect();
    exports.sort();
    let mut export_seeds = Vec::new();
    for &(_, a) in &exports {
        if starts.contains(&a) {
            export_seeds.push(a);
        } else if (base..image_end).contains(&a) {
            // Exported data: the code pointers in it, and in the data it points to (one level:
            // a table of descriptors with their functions).
            let words = |at: u32, len: u32| {
                (0..len / 4)
                    .map(move |k| at + 4 * k)
                    .take_while(|p| p + 4 <= image_end)
                    .map(|p| state.mem.read::<u32>(p))
            };
            for v in words(a, 0x1000) {
                if starts.contains(&v) {
                    export_seeds.push(v);
                } else if in_data(v) {
                    export_seeds.extend(words(v, 0x100).filter(|w| starts.contains(w)));
                }
            }
        }
    }
    log::info!(
        "{stem}: {} blocks, {} imports, {} code addresses taken",
        blocks.len(),
        imports.len(),
        taken.len()
    );
    Ok(Mod {
        stem,
        base,
        size,
        entry,
        is_dll,
        exports,
        export_seeds,
        tls,
        blocks,
        taken,
        imports,
        gpa_sites,
        gpa_loads,
        known_strings,
        strings,
        clsids: clsids_found,
        guids,
        entries_file,
    })
}

/// How a block was first reached.
#[derive(Clone, Copy)]
struct Visit {
    tier: u8,
    /// The function it is in (the entry the walk came through).
    func: u32,
}

/// First reach of an import: tier, the referencing instruction, the block, the function.
#[derive(Clone, Copy)]
struct Reach {
    tier: u8,
    site: u32,
    func: u32,
}

struct Program {
    mods: Vec<Mod>,
    /// Block address -> module index.
    owner: HashMap<u32, usize>,
    visits: HashMap<u32, Visit>,
    /// Function -> (caller function, call site), first seen.
    callers: HashMap<u32, (u32, u32)>,
    /// (module, import index) -> first reach.
    reached: HashMap<(usize, usize), Reach>,
    any_indirect: bool,
    /// Names of export addresses, module entries and TLS callbacks.
    names: HashMap<u32, String>,
}

impl Program {
    fn walk(&mut self) {
        let mut queue: VecDeque<(u32, u32, u32)> = VecDeque::new();
        // Tier 1 leaves the code addresses it takes to tier 2.
        let mut deferred: Vec<(u32, u32, u32)> = Vec::new();
        for tier in 1..=4u8 {
            let mut seeds: Vec<u32> = Vec::new();
            for m in &self.mods {
                match tier {
                    1 => {
                        seeds.push(m.entry);
                        seeds.extend(m.tls.iter().copied());
                    }
                    3 => seeds.extend(m.export_seeds.iter().copied()),
                    4 if self.any_indirect => seeds.extend(m.taken.iter().copied()),
                    _ => {}
                }
            }
            if tier == 2 {
                queue.extend(deferred.drain(..));
            }
            for s in seeds {
                queue.push_back((s, s, 0));
            }
            while let Some((addr, func, parent)) = queue.pop_front() {
                if self.visits.contains_key(&addr) {
                    continue;
                }
                let Some(&mi) = self.owner.get(&addr) else {
                    continue;
                };
                self.visits.insert(addr, Visit { tier, func });
                let m = &self.mods[mi];
                let b = &m.blocks[&addr];
                if b.indirect {
                    self.any_indirect = true;
                }
                for &s in &b.succ {
                    queue.push_back((s, func, addr));
                }
                for &c in &b.calls {
                    self.callers.entry(c).or_insert((func, b.last));
                    queue.push_back((c, c, addr));
                }
                for &p in &b.ptrs {
                    self.callers.entry(p).or_insert((func, b.last));
                    if tier == 1 {
                        deferred.push((p, p, addr));
                    } else {
                        queue.push_back((p, p, addr));
                    }
                }
                for &(site, k) in &b.refs {
                    let imp = &m.imports[k];
                    if imp.module {
                        self.callers.entry(imp.addr).or_insert((func, site));
                        queue.push_back((imp.addr, imp.addr, addr));
                        continue;
                    }
                    // A thunk's site is its caller's call.
                    let (site, f) = match (b.thunk, parent) {
                        (true, p) if p != 0 => {
                            let pb = &self.mods[self.owner[&p]].blocks[&p];
                            (pb.last, self.visits[&p].func)
                        }
                        _ => (site, func),
                    };
                    self.reached.entry((mi, k)).or_insert(Reach {
                        tier,
                        site,
                        func: f,
                    });
                }
            }
        }
    }

    fn name(&self, addr: u32) -> String {
        if let Some(n) = self.names.get(&addr) {
            return n.clone();
        }
        for m in &self.mods {
            if (m.base..m.base + m.size).contains(&addr) {
                return format!("{}+{:#x} ({addr:#x})", m.stem, addr - m.base);
            }
        }
        format!("{addr:#x}")
    }

    /// The call chain from a root to `func`: root first.
    fn chain(&self, func: u32) -> Vec<String> {
        let mut v = vec![self.name(func)];
        let mut f = func;
        let mut seen = HashSet::new();
        while let Some(&(caller, _)) = self.callers.get(&f) {
            if !seen.insert(caller) || caller == f {
                break;
            }
            if v.len() >= 16 {
                v.push("...".into());
                break;
            }
            v.push(self.name(caller));
            f = caller;
        }
        v.reverse();
        v
    }
}

/// The name of a well-known export imported by ordinal (Winsock's fixed ordinals, OLE
/// automation's), for the report.
fn ordinal_name(dll: &str, func: &str) -> Option<&'static str> {
    let n: u32 = func.strip_prefix("ordinal")?.parse().ok()?;
    Some(match (dll, n) {
        ("ws2_32" | "wsock32", 1) => "accept",
        ("ws2_32" | "wsock32", 2) => "bind",
        ("ws2_32" | "wsock32", 3) => "closesocket",
        ("ws2_32" | "wsock32", 4) => "connect",
        ("ws2_32" | "wsock32", 5) => "getpeername",
        ("ws2_32" | "wsock32", 6) => "getsockname",
        ("ws2_32" | "wsock32", 7) => "getsockopt",
        ("ws2_32" | "wsock32", 8) => "htonl",
        ("ws2_32" | "wsock32", 9) => "htons",
        ("ws2_32" | "wsock32", 10) => "ioctlsocket",
        ("ws2_32" | "wsock32", 11) => "inet_addr",
        ("ws2_32" | "wsock32", 12) => "inet_ntoa",
        ("ws2_32" | "wsock32", 13) => "listen",
        ("ws2_32" | "wsock32", 14) => "ntohl",
        ("ws2_32" | "wsock32", 15) => "ntohs",
        ("ws2_32" | "wsock32", 16) => "recv",
        ("ws2_32" | "wsock32", 17) => "recvfrom",
        ("ws2_32" | "wsock32", 18) => "select",
        ("ws2_32" | "wsock32", 19) => "send",
        ("ws2_32" | "wsock32", 20) => "sendto",
        ("ws2_32" | "wsock32", 21) => "setsockopt",
        ("ws2_32" | "wsock32", 22) => "shutdown",
        ("ws2_32" | "wsock32", 23) => "socket",
        ("ws2_32" | "wsock32", 51) => "gethostbyaddr",
        ("ws2_32" | "wsock32", 52) => "gethostbyname",
        ("ws2_32" | "wsock32", 55) => "getservbyname",
        ("ws2_32" | "wsock32", 56) => "getservbyport",
        ("ws2_32" | "wsock32", 57) => "gethostname",
        ("ws2_32" | "wsock32", 111) => "WSAGetLastError",
        ("ws2_32" | "wsock32", 115) => "WSAStartup",
        ("ws2_32" | "wsock32", 116) => "WSACleanup",
        ("ws2_32" | "wsock32", 151) => "__WSAFDIsSet",
        // wsock32 only (dlls/wsock32/wsock32.spec: forwarded to mswsock).
        ("wsock32", 1141) => "AcceptEx",
        ("wsock32", 1142) => "GetAcceptExSockaddrs",
        ("oleaut32", 2) => "SysAllocString",
        ("oleaut32", 6) => "SysFreeString",
        ("oleaut32", 7) => "SysStringLen",
        ("oleaut32", 8) => "VariantInit",
        ("oleaut32", 9) => "VariantClear",
        _ => return None,
    })
}

fn tier_name(t: Option<u8>) -> &'static str {
    match t {
        Some(1) => "direct",
        Some(2) => "callback",
        Some(3) => "export",
        Some(4) => "indirect",
        _ => "unreached",
    }
}

fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// One reportable import of the program (all modules).
struct Row {
    dll: String,
    func: String,
    class: Class,
    /// Best tier over the modules that reference it.
    tier: Option<u8>,
    /// (module stem, reach) per module that imports it.
    uses: Vec<(String, Option<Reach>)>,
    ran: bool,
}

/// tc --report-imports: write the report of the program `layout_path` to opts.out.
pub fn run(layout_path: &str, opts: Options) -> anyhow::Result<()> {
    let layout = Layout::load(layout_path)?;
    let from_list = opts.have.is_some();
    let have = opts.have.clone().unwrap_or_else(|| {
        winapi::EXPORT_KINDS
            .iter()
            .map(|(k, _)| k.to_string())
            .collect()
    });
    // Function names (not COM methods: tools/winapi_have.py also lists an interface's methods
    // as "dll::Method", which would match error messages naming them).
    let methods: HashSet<(&str, &str)> = have
        .iter()
        .filter_map(|k| {
            let v: Vec<&str> = k.split("::").collect();
            (v.len() == 3).then(|| (v[0], v[2]))
        })
        .collect();
    let mut known: HashMap<String, Vec<String>> = HashMap::new();
    for key in &have {
        let mut parts = key.split("::");
        if let (Some(d), Some(f), None) = (parts.next(), parts.next(), parts.next())
            && !methods.contains(&(d, f))
        {
            known.entry(f.to_string()).or_default().push(d.to_string());
        }
    }
    let unlisted: Vec<&str> = winapi::EXPORT_KINDS
        .iter()
        .map(|(k, _)| *k)
        .filter(|k| !have.contains(*k))
        .collect();
    let ctx = Ctx {
        layout: &layout,
        have,
        known,
    };

    let mut mods = Vec::new();
    for i in 0..layout.modules.len() {
        mods.push(summarize(layout_path, i, &opts, &ctx)?);
    }
    let mut owner = HashMap::new();
    let mut names = HashMap::new();
    for (mi, m) in mods.iter().enumerate() {
        for &a in m.blocks.keys() {
            owner.insert(a, mi);
        }
        for (n, a) in &m.exports {
            names.entry(*a).or_insert(format!("{}!{n}", m.stem));
        }
        names.insert(
            m.entry,
            format!("{}!{}", m.stem, if m.is_dll { "DllMain" } else { "entry" }),
        );
        for &t in &m.tls {
            names.insert(t, format!("{}!tls_callback", m.stem));
        }
    }
    let mut p = Program {
        mods,
        owner,
        visits: HashMap::new(),
        callers: HashMap::new(),
        reached: HashMap::new(),
        any_indirect: false,
        names,
    };
    p.walk();

    // The run's call profile: builtin addresses called, and import sites that ran.
    let mut ran_targets: HashSet<u32> = HashSet::new();
    let mut ran_sites: HashSet<u32> = HashSet::new();
    if let Some(path) = &opts.profile {
        for line in std::fs::read_to_string(path)?.lines() {
            let w: Vec<&str> = line.split_whitespace().collect();
            if w.len() >= 3
                && let (Ok(s), Ok(t)) =
                    (u32::from_str_radix(w[1], 16), u32::from_str_radix(w[2], 16))
            {
                ran_sites.insert(s);
                ran_targets.insert(t);
            }
        }
    }
    // How much of the profile this layout explains (a profile of another layout or winapi
    // version numbers its builtins differently).
    let builtin_addrs: HashSet<u32> = layout.builtins.values().copied().collect();
    let profile_builtins = ran_targets
        .iter()
        .filter(|t| builtin_addrs.contains(t))
        .count();

    // Program-wide rows: one per (dll, func) that isn't implemented.
    let mut rows: BTreeMap<(String, String), Row> = BTreeMap::new();
    for (mi, m) in p.mods.iter().enumerate() {
        for (k, imp) in m.imports.iter().enumerate() {
            if imp.module || imp.data || !imp.stat {
                continue;
            }
            let class = ctx.class(&imp.dll, &imp.func);
            if !class.reportable() {
                continue;
            }
            let reach = p.reached.get(&(mi, k)).copied();
            let row = rows
                .entry((imp.dll.clone(), imp.func.clone()))
                .or_insert(Row {
                    dll: imp.dll.clone(),
                    func: imp.func.clone(),
                    class,
                    tier: None,
                    uses: Vec::new(),
                    ran: false,
                });
            if let Some(r) = reach {
                row.tier = Some(row.tier.map_or(r.tier, |t| t.min(r.tier)));
                if ran_sites.contains(&r.site) {
                    row.ran = true;
                }
            }
            if ran_targets.contains(&imp.addr) {
                row.ran = true;
            }
            row.uses.push((m.stem.clone(), reach));
        }
    }
    let mut rows: Vec<Row> = rows.into_values().collect();
    rows.sort_by_key(|r| {
        (
            r.tier.unwrap_or(9),
            match r.class {
                Class::Missing => 0,
                Class::Stub(_) => 1,
                Class::Partial(_) => 2,
                Class::Implemented => 3,
            },
            r.dll.clone(),
            r.func.clone(),
        )
    });

    // GetProcAddress names: (name, modules, at a call site, status).
    let module_export = |name: &str| {
        p.mods
            .iter()
            .find(|m| m.exports.iter().any(|(n, _)| n == name))
            .map(|m| m.stem.clone())
    };
    let gpa_status = |name: &str| -> (String, String) {
        if let Some(stem) = module_export(name) {
            return ("module-export".into(), stem);
        }
        let mut dlls: Vec<&String> = layout
            .builtins
            .keys()
            .filter(|(_, f)| f == name)
            .map(|(d, _)| d)
            .collect();
        dlls.sort();
        if let Some(d) = dlls.first() {
            return (gpa_builtin_status(ctx.class(d, name)).into(), d.to_string());
        }
        if let Some(ds) = ctx.known.get(name) {
            return (
                "winapi-has-no-address (GetProcAddress returns NULL; needs a DYNAMIC_EXPORTS entry \
                 or a layer 'dynamic <dll> <func>' line)"
                    .into(),
                ds.join(","),
            );
        }
        (
            "unknown-to-winapi (GetProcAddress returns NULL)".into(),
            String::new(),
        )
    };
    // name -> (status, dll, [(module, site, tier)], in strings of modules)
    struct Gpa {
        status: String,
        dll: String,
        sites: Vec<(String, u32, Option<u8>)>,
        strings: Vec<String>,
    }
    let mut gpas: BTreeMap<String, Gpa> = BTreeMap::new();
    for m in &p.mods {
        // A `call reg` site counts when the register was loaded with GetProcAddress in the
        // same function (or block).
        let func_of = |b: u32| p.visits.get(&b).map(|v| v.func);
        for (site, name, via) in &m.gpa_sites {
            if let Some((blk, reg)) = via
                && !m.gpa_loads.iter().any(|(lb, lr)| {
                    lr == reg
                        && (lb == blk || (func_of(*lb).is_some() && func_of(*lb) == func_of(*blk)))
                })
            {
                continue;
            }
            // The block containing the site: the greatest block start <= site.
            let tier = m
                .blocks
                .keys()
                .filter(|&&a| a <= *site)
                .max()
                .and_then(|a| p.visits.get(a))
                .map(|v| v.tier);
            let e = gpas.entry(name.clone()).or_insert_with(|| {
                let (status, dll) = gpa_status(name);
                Gpa {
                    status,
                    dll,
                    sites: Vec::new(),
                    strings: Vec::new(),
                }
            });
            e.sites.push((m.stem.clone(), *site, tier));
        }
        for name in &m.known_strings {
            let e = gpas.entry(name.clone()).or_insert_with(|| {
                let (status, dll) = gpa_status(name);
                Gpa {
                    status,
                    dll,
                    sites: Vec::new(),
                    strings: Vec::new(),
                }
            });
            e.strings.push(m.stem.clone());
        }
    }
    // Only names a module doesn't import statically matter (an imported one resolves as an
    // import).
    let imported: HashSet<&str> = p
        .mods
        .iter()
        .flat_map(|m| m.imports.iter().filter(|i| i.stat).map(|i| i.func.as_str()))
        .collect();
    // Nor do the strings of a module's own export table.
    gpas.retain(|n, g| {
        !g.sites.is_empty() || (!imported.contains(n.as_str()) && g.status != "module-export")
    });

    // Known interface and class ids in the images: which winapi lacks or only stubs, and whether
    // code that refers to them is reached.
    struct GuidRow {
        name: &'static str,
        family: &'static str,
        status: &'static str,
        methods: usize,
        bad: usize,
        tier: Option<u8>,
        /// (module, GUID address, [(code site, its block's tier)])
        refs: Vec<(String, u32, Vec<(u32, Option<u8>)>)>,
        /// Sites in the program's own QueryInterface (it implements the interface).
        own: Vec<u32>,
    }
    let mut guid_rows: BTreeMap<&'static str, GuidRow> = BTreeMap::new();
    for m in &p.mods {
        let mut starts: Vec<u32> = m.blocks.keys().copied().collect();
        starts.sort_unstable();
        let tier_at = |site: u32| -> Option<u8> {
            let i = starts.partition_point(|&a| a <= site);
            let b = *starts.get(i.checked_sub(1)?)?;
            // Within the block: up to its last instruction (and that instruction's bytes).
            (site <= m.blocks[&b].last + 15)
                .then(|| p.visits.get(&b).map(|v| v.tier))
                .flatten()
        };
        for g in &m.guids {
            let (name, _, family) = winapi::iids::KNOWN[g.known];
            let row = guid_rows.entry(name).or_insert_with(|| {
                let (status, methods, bad) = guid_status(name);
                GuidRow {
                    name,
                    family,
                    status,
                    methods,
                    bad,
                    tier: None,
                    refs: Vec::new(),
                    own: Vec::new(),
                }
            });
            row.own.extend(&g.own);
            let sites: Vec<(u32, Option<u8>)> = g.sites.iter().map(|&s| (s, tier_at(s))).collect();
            for t in sites.iter().filter_map(|s| s.1) {
                row.tier = Some(row.tier.map_or(t, |r| r.min(t)));
            }
            row.refs.push((m.stem.clone(), g.addr, sites));
        }
    }
    let mut guid_rows: Vec<GuidRow> = guid_rows.into_values().collect();
    let status_rank = |s: &str| match s {
        "missing" => 0,
        "stub" => 1,
        "partial" => 2,
        _ => 3,
    };
    guid_rows.sort_by_key(|r| (status_rank(r.status), r.tier.unwrap_or(9), r.name));

    // COM: factories the program uses, and the stub/missing methods of their interfaces.
    let layout_text = std::fs::read_to_string(layout_path)?;
    let dynamic: Vec<String> = layout_text
        .lines()
        .filter_map(|l| l.split('#').next().unwrap().trim().strip_prefix("dynamic "))
        .map(|d| d.trim().to_ascii_lowercase())
        .collect();
    let mut com: BTreeMap<&str, Vec<String>> = BTreeMap::new(); // iface dll -> evidence
    for &(dll, factory, ifaces) in FACTORIES {
        // DirectInputCreateA: dinput7's object when the layout opts in, else dinput's.
        if factory == "DirectInputCreateA" && (ifaces == "dinput7") != dinput7_opted_in(&dynamic) {
            continue;
        }
        let mut why = Vec::new();
        for m in &p.mods {
            if m.imports
                .iter()
                .any(|i| i.stat && i.dll == dll && i.func == factory)
            {
                why.push(format!("{} imports {dll}!{factory}", m.stem));
            }
            if m.gpa_sites.iter().any(|(_, n, _)| n == factory) {
                why.push(format!("{} GetProcAddress(\"{factory}\")", m.stem));
            } else if m.strings.contains(factory) {
                why.push(format!("{} has the string \"{factory}\"", m.stem));
            }
            if m.clsids.contains(&factory) {
                why.push(format!("{} has {factory}", m.stem));
            }
        }
        if !why.is_empty() {
            for d in [dll, ifaces] {
                let line = format!("layout: dynamic {d}");
                if dynamic.iter().any(|x| x == d) && !why.contains(&line) {
                    why.push(line);
                }
            }
            let e = com.entry(ifaces).or_default();
            for w in why {
                if !e.contains(&w) {
                    e.push(w);
                }
            }
        }
    }
    struct ComIface {
        dll: String,
        iface: String,
        methods: usize,
        bad: Vec<(String, Class)>,
    }
    let mut com_rows: Vec<ComIface> = Vec::new();
    for dll in com.keys() {
        for (iface, owner, methods) in interfaces_owned(dll) {
            let bad: Vec<(String, Class)> = methods
                .iter()
                .map(|mth| (mth.clone(), ctx.class(owner, &format!("{iface}::{mth}"))))
                .filter(|(_, c)| c.reportable())
                .collect();
            com_rows.push(ComIface {
                dll: dll.to_string(),
                iface,
                methods: methods.len(),
                bad,
            });
        }
    }

    // ---- text ----
    let lstem = std::path::Path::new(layout_path)
        .file_stem()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let mut t = String::new();
    let _ = writeln!(t, "# Import report: {layout_path}");
    let _ = writeln!(
        t,
        "winapi list: {}{}",
        if from_list {
            "--builtins file"
        } else {
            "winapi::EXPORT_KINDS"
        },
        match &opts.profile {
            Some(path) => format!(
                "; call profile {path} merged (ran = seen in it): {} targets, {profile_builtins} \
                 of them builtins of this layout",
                ran_targets.len()
            ),
            None => String::new(),
        }
    );
    let mut hist = [0usize; 9];
    for (_, k) in winapi::EXPORT_KINDS {
        hist[(*k as usize).min(8)] += 1;
    }
    let _ = writeln!(
        t,
        "winapi: {} builtins: {} implemented, {} todo, {} fails (unimplemented_call), {} stub \
         (dllexport(stub)), {} partial-todo, {} partial-stub, {} partial-panic, {} ignores (all arguments ignored, success returned), {} ignores-fails (all \
         arguments ignored, a failure code returned)",
        winapi::EXPORT_KINDS.len(),
        hist[0],
        hist[1],
        hist[2],
        hist[3],
        hist[4],
        hist[5],
        hist[6],
        hist[7],
        hist[8]
    );
    if from_list && !unlisted.is_empty() {
        let _ = writeln!(
            t,
            "warning: {} winapi builtins are not in the --builtins list (first: {})",
            unlisted.len(),
            unlisted
                .iter()
                .take(5)
                .cloned()
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
    let _ = writeln!(
        t,
        "tiers: direct = from the exe/DLL entries and TLS callbacks through direct jumps and \
         calls; callback = also through code addresses taken by reached code (callbacks, \
         vtables, function tables); export = also from every module export; indirect = also \
         from every code address taken anywhere (conservative)"
    );
    let _ = writeln!(t, "\n## Modules");
    for m in &p.mods {
        let mut classes = [0usize; 4];
        for imp in m.imports.iter().filter(|i| i.stat && !i.module && !i.data) {
            classes[match ctx.class(&imp.dll, &imp.func) {
                Class::Implemented => 0,
                Class::Partial(_) => 1,
                Class::Stub(_) => 2,
                Class::Missing => 3,
            }] += 1;
        }
        let mut by_tier = [0usize; 5];
        for a in m.blocks.keys() {
            by_tier[p.visits.get(a).map_or(0, |v| v.tier as usize)] += 1;
        }
        let _ = writeln!(
            t,
            "- {} at {:#x}: {} blocks (by tier: {} direct, {} callback, {} export, {} indirect, {} \
             unreached), {} imports ({} system: {} implemented, {} partial, {} stub, {} missing), \
             {} exports, {} TLS callbacks{}",
            m.stem,
            m.base,
            m.blocks.len(),
            by_tier[1],
            by_tier[2],
            by_tier[3],
            by_tier[4],
            by_tier[0],
            m.imports.iter().filter(|i| i.stat).count(),
            classes.iter().sum::<usize>(),
            classes[0],
            classes[1],
            classes[2],
            classes[3],
            m.exports.len(),
            m.tls.len(),
            m.entries_file
                .as_ref()
                .map(|f| format!(", entries {f}"))
                .unwrap_or_default()
        );
    }
    let count = |c: &dyn Fn(&Row) -> bool| rows.iter().filter(|r| c(r)).count();
    let _ = writeln!(t, "\n## Summary (distinct functions, all modules)");
    for (label, tier) in [
        ("direct", Some(1)),
        ("callback", Some(2)),
        ("export", Some(3)),
        ("indirect", Some(4)),
        ("unreached", None),
    ] {
        let _ = writeln!(
            t,
            "- {label}: {} missing, {} stub, {} partial",
            count(&|r| r.tier == tier && r.class == Class::Missing),
            count(&|r| r.tier == tier && matches!(r.class, Class::Stub(_))),
            count(&|r| r.tier == tier && matches!(r.class, Class::Partial(_))),
        );
    }
    let _ = writeln!(
        t,
        "\n## Imports not implemented (reachable first; partial = a stub on some path only)"
    );
    for r in &rows {
        let _ = writeln!(
            t,
            "{:<9} {:<13} {}!{}{}{}",
            tier_name(r.tier),
            r.class.kind(),
            r.dll,
            r.func,
            ordinal_name(&r.dll, &r.func)
                .map(|n| format!(" ({n})"))
                .unwrap_or_default(),
            if r.ran { "  [ran]" } else { "" }
        );
        for (stem, reach) in &r.uses {
            match reach {
                Some(re) => {
                    let _ = writeln!(
                        t,
                        "      {stem}: {} at {:#x} in {}\n        via {}",
                        tier_name(Some(re.tier)),
                        re.site,
                        p.name(re.func),
                        p.chain(re.func).join(" > ")
                    );
                }
                None => {
                    let _ = writeln!(t, "      {stem}: no reached reference");
                }
            }
        }
    }
    let _ = writeln!(
        t,
        "\n## GetProcAddress names (call sites, and strings naming functions winapi has)"
    );
    for (name, g) in &gpas {
        let sites: Vec<String> = g
            .sites
            .iter()
            .map(|(s, a, tier)| format!("{s}@{a:#x} ({})", tier_name(*tier)))
            .collect();
        let _ = writeln!(
            t,
            "- {name}: {}{}{}{}",
            g.status,
            if g.dll.is_empty() {
                String::new()
            } else {
                format!(" [{}]", g.dll)
            },
            if sites.is_empty() {
                String::new()
            } else {
                format!("; call sites {}", sites.join(", "))
            },
            if g.strings.is_empty() {
                String::new()
            } else {
                format!("; string in {}", g.strings.join(", "))
            },
        );
    }
    let _ = writeln!(
        t,
        "\n## COM interfaces of the factories used (methods not implemented; which methods the \
         code calls through the vtable isn't known statically)"
    );
    for (dll, why) in &com {
        let _ = writeln!(t, "- {dll}: {}", why.join("; "));
        for c in com_rows.iter().filter(|c| c.dll == *dll) {
            if c.bad.is_empty() {
                let _ = writeln!(t, "    {}: all {} methods implemented", c.iface, c.methods);
                continue;
            }
            let list: Vec<String> = c
                .bad
                .iter()
                .map(|(m, cl)| format!("{m} ({})", cl.kind()))
                .collect();
            let _ = writeln!(
                t,
                "    {}: {}/{} not implemented: {}",
                c.iface,
                c.bad.len(),
                c.methods,
                list.join(", ")
            );
        }
    }

    let _ = writeln!(
        t,
        "\n## COM interface and class ids in the images (winapi iids.rs): how winapi provides \
         each (missing, stub: every method a stub, partial, implemented), and the best tier of \
         the code referring to it"
    );
    for r in &guid_rows {
        let refs: Vec<String> = r
            .refs
            .iter()
            .map(|(m, a, sites)| {
                let shown: Vec<String> = sites
                    .iter()
                    .take(4)
                    .map(|(s, t)| format!("{s:#x} {}", tier_name(*t)))
                    .collect();
                format!(
                    "{m}@{a:#x}{}",
                    if sites.is_empty() {
                        " (no code reference found)".to_string()
                    } else {
                        format!(" <- {}", shown.join(", "))
                    }
                )
            })
            .collect();
        let own = if r.own.is_empty() {
            String::new()
        } else {
            let a: Vec<String> = r.own.iter().take(4).map(|a| format!("{a:#x}")).collect();
            format!(
                "; the program's own QueryInterface compares it at {}",
                a.join(", ")
            )
        };
        let _ = writeln!(
            t,
            "- {} [{}] {}{}, {}: {}{own}",
            r.name,
            r.family,
            r.status,
            if r.methods > 0 {
                format!(" ({}/{} methods stubs)", r.bad, r.methods)
            } else {
                String::new()
            },
            tier_name(r.tier),
            refs.join("; ")
        );
    }

    // ---- JSON ----
    let mut j = String::new();
    let _ = write!(
        j,
        "{{\"format\":\"theseus-import-report/1\",\"layout\":{},\"modules\":[",
        json_str(layout_path)
    );
    for (i, m) in p.mods.iter().enumerate() {
        let _ = write!(
            j,
            "{}{{\"stem\":{},\"base\":\"{:#x}\",\"blocks\":{},\"reached\":{},\"tls\":{},\"imports\":[",
            if i > 0 { "," } else { "" },
            json_str(&m.stem),
            m.base,
            m.blocks.len(),
            m.blocks.keys().filter(|a| p.visits.contains_key(a)).count(),
            m.tls.len()
        );
        // Every import of the module's import table: from another module of the program, a
        // data import, or a system import with its class and reach.
        let mut first = true;
        for (k, imp) in m.imports.iter().enumerate().filter(|(_, i)| i.stat) {
            let (class, kind) = if imp.module {
                ("module", "module")
            } else if imp.data {
                ("data", "data")
            } else {
                let c = ctx.class(&imp.dll, &imp.func);
                (c.name(), c.kind())
            };
            let reach = p.reached.get(&(i, k));
            let _ = write!(
                j,
                "{}{{\"dll\":{},\"func\":{},\"class\":\"{class}\",\"kind\":\"{kind}\",\"tier\":\"{}\"}}",
                if first { "" } else { "," },
                json_str(&imp.dll),
                json_str(&imp.func),
                tier_name(reach.map(|r| r.tier))
            );
            first = false;
        }
        j.push_str("]}");
    }
    j.push_str("],\"imports\":[");
    for (i, r) in rows.iter().enumerate() {
        let _ = write!(
            j,
            "{}{{\"dll\":{},\"func\":{},\"class\":\"{}\",\"kind\":\"{}\",\"tier\":\"{}\",\"ran\":{},\"uses\":[",
            if i > 0 { "," } else { "" },
            json_str(&r.dll),
            json_str(&r.func),
            r.class.name(),
            r.class.kind(),
            tier_name(r.tier),
            r.ran
        );
        for (k, (stem, reach)) in r.uses.iter().enumerate() {
            let _ = write!(
                j,
                "{}{{\"module\":{}",
                if k > 0 { "," } else { "" },
                json_str(stem)
            );
            if let Some(re) = reach {
                let chain: Vec<String> = p.chain(re.func).iter().map(|s| json_str(s)).collect();
                let _ = write!(
                    j,
                    ",\"tier\":\"{}\",\"site\":\"{:#x}\",\"function\":{},\"chain\":[{}]",
                    tier_name(Some(re.tier)),
                    re.site,
                    json_str(&p.name(re.func)),
                    chain.join(",")
                );
            }
            j.push('}');
        }
        j.push_str("]}");
    }
    j.push_str("],\"getprocaddress\":[");
    for (i, (name, g)) in gpas.iter().enumerate() {
        let sites: Vec<String> = g
            .sites
            .iter()
            .map(|(s, a, tier)| {
                format!(
                    "{{\"module\":{},\"site\":\"{a:#x}\",\"tier\":\"{}\"}}",
                    json_str(s),
                    tier_name(*tier)
                )
            })
            .collect();
        let strs: Vec<String> = g.strings.iter().map(|s| json_str(s)).collect();
        let _ = write!(
            j,
            "{}{{\"name\":{},\"status\":{},\"dll\":{},\"sites\":[{}],\"strings\":[{}]}}",
            if i > 0 { "," } else { "" },
            json_str(name),
            json_str(&g.status),
            json_str(&g.dll),
            sites.join(","),
            strs.join(",")
        );
    }
    j.push_str("],\"com\":[");
    for (i, c) in com_rows.iter().enumerate() {
        let bad: Vec<String> = c
            .bad
            .iter()
            .map(|(m, cl)| format!("{{\"method\":{},\"kind\":\"{}\"}}", json_str(m), cl.kind()))
            .collect();
        let why: Vec<String> = com[c.dll.as_str()].iter().map(|s| json_str(s)).collect();
        let _ = write!(
            j,
            "{}{{\"dll\":{},\"interface\":{},\"methods\":{},\"evidence\":[{}],\"not_implemented\":[{}]}}",
            if i > 0 { "," } else { "" },
            json_str(&c.dll),
            json_str(&c.iface),
            c.methods,
            why.join(","),
            bad.join(",")
        );
    }
    j.push_str("],\"guids\":[");
    for (i, r) in guid_rows.iter().enumerate() {
        let refs: Vec<String> = r
            .refs
            .iter()
            .map(|(m, a, sites)| {
                let sites: Vec<String> = sites
                    .iter()
                    .map(|(s, t)| format!("{{\"site\":\"{s:#x}\",\"tier\":\"{}\"}}", tier_name(*t)))
                    .collect();
                format!(
                    "{{\"module\":{},\"addr\":\"{a:#x}\",\"sites\":[{}]}}",
                    json_str(m),
                    sites.join(",")
                )
            })
            .collect();
        let _ = write!(
            j,
            "{}{{\"name\":{},\"family\":{},\"status\":\"{}\",\"methods\":{},\"stub_methods\":{},\"tier\":\"{}\",\"refs\":[{}],\"own_qi\":[{}]}}",
            if i > 0 { "," } else { "" },
            json_str(r.name),
            json_str(r.family),
            r.status,
            r.methods,
            r.bad,
            tier_name(r.tier),
            refs.join(","),
            r.own
                .iter()
                .map(|a| format!("\"{a:#x}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
    }
    j.push_str("]}\n");

    std::fs::create_dir_all(&opts.out)?;
    let txt = format!("{}/{lstem}.txt", opts.out);
    std::fs::write(&txt, &t)?;
    std::fs::write(format!("{}/{lstem}.json", opts.out), &j)?;
    log::info!("import report: {txt}");
    Ok(())
}

/// A GetProcAddress name's status when a builtin of the layout has it, by its class. A builtin
/// implemented but for some path (a stub or todo there) is a partial stub; one that only ignores
/// its arguments (the derive's IGNORES heuristic, which the import gate counts and doesn't fail
/// for imports either: issue 2163) is "builtin-ignores".
fn gpa_builtin_status(c: Class) -> &'static str {
    match c {
        Class::Missing => "builtin-missing (GetProcAddress returns NULL)",
        Class::Stub(_) => "builtin-stub",
        Class::Partial(winapi::stub_kind::IGNORES) => "builtin-ignores",
        Class::Partial(winapi::stub_kind::IGNORES_FAILS) => "builtin-ignores-fails",
        Class::Partial(_) => "builtin-partial-stub",
        Class::Implemented => "resolves",
    }
}

#[cfg(test)]
#[path = "stubreport_tests_gpa_push.rs"]
mod tests_gpa_push;

#[cfg(test)]
#[path = "stubreport_tests_guids.rs"]
mod tests_guids;

#[cfg(test)]
#[path = "stubreport_tests_dinput7.rs"]
mod tests_dinput7;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_path_like_translate_program() {
        let p = entries_path("/x/hitman.layout", "/g/msvcr71.dll");
        assert_eq!(p, std::path::PathBuf::from("/x/msvcr71.entries"));
        let p = entries_path("/x/q.layout", "/g/ioquake3.x86_64.exe");
        assert_eq!(p, std::path::PathBuf::from("/x/ioquake3_x86_64.entries"));
    }

    #[test]
    fn winapi_stub_kinds() {
        use winapi::stub_kind::*;
        // dllexport(stub): log-and-succeed.
        assert_eq!(
            winapi::export_kind("kernel32::RtlCaptureContext"),
            Some(EXPLICIT)
        );
        // An implemented function.
        assert_eq!(winapi::export_kind("kernel32::GetLastError"), Some(NONE));
        // The stub set shrinks as stubs get implemented (issue 2438: the k32console + u32icon batch took it
        // to 50 and failed a fixed "> 50"), so check membership, not a count of our own data.
        let stubs = winapi::stub_exports().count();
        assert!(stubs > 0);
        assert!(winapi::stub_exports().any(|(k, _)| k == "kernel32::RtlCaptureContext"));
        assert!(!winapi::stub_exports().any(|(k, _)| k == "kernel32::GetLastError"));
        let mut have: HashSet<String> = winapi::EXPORT_KINDS
            .iter()
            .map(|(k, _)| k.to_string())
            .collect();
        let n = remove_stubs(&mut have);
        // EXPORT_KINDS keys are unique, so every whole stub is removed once.
        assert_eq!(n, stubs);
        assert!(!have.contains("kernel32::RtlCaptureContext"));
        assert!(have.contains("kernel32::GetLastError"));
        // Sorted, for export_kind's binary search.
        assert!(winapi::EXPORT_KINDS.windows(2).all(|w| w[0].0 < w[1].0));
    }
}
