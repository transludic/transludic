use std::collections::{HashMap, HashSet};

use crate::memory::Memory;

mod codegen;
pub mod com;
pub mod dosreport;
pub mod exe;
/// What a function's blocks read and keep, shared with the jit crate (its tests are there:
/// tests_facts*.rs).
#[path = "../../win32/pe-interp/jit/src/facts.rs"]
#[allow(dead_code, clippy::all)]
mod facts;
// The JIT's region IR, x86 front end and LLVM back end (win32/pe-interp/jit/src), included rather
// than depended on (theseus-jit brings wasmtime) for tc IR mode (codegen/tcir.rs). A shared crate
// replaces these once the JIT lanes settle; the JIT lanes own the files.
#[path = "../../win32/pe-interp/jit/src/calls.rs"]
#[allow(dead_code, clippy::all)]
mod calls;
#[path = "../../win32/pe-interp/jit/src/front.rs"]
#[allow(dead_code, clippy::all)]
mod front;
// The same for 64-bit code (codegen/tcir_long.rs; ticket 2853).
#[path = "../../win32/pe-interp/jit/src/front_long.rs"]
#[allow(dead_code, clippy::all)]
mod front_long;
mod gather;
#[path = "../../win32/pe-interp/jit/src/ir.rs"]
#[allow(dead_code, clippy::all)]
mod ir;
#[path = "../../win32/pe-interp/jit/src/ir_long.rs"]
#[allow(dead_code, clippy::all)]
mod ir_long;
pub mod layout;
#[path = "../../win32/pe-interp/jit/src/llvm.rs"]
#[allow(dead_code, clippy::all)]
mod llvm;
#[path = "../../win32/pe-interp/jit/src/llvm_long.rs"]
#[allow(dead_code, clippy::all)]
mod llvm_long;
mod memory;
pub mod stubreport;
mod tables;
/// llvm.rs is the JIT's file and calls its test crate's check of each written module
/// (jit/src/tests_tcgeneric.rs `written`: no x86-only text in the generic variant; `wasm_loads`:
/// the text for wasm differs only in its shared words' loads) under
/// `cfg(test)`. That check runs in the JIT's tests; tc's own tests compile the same line and
/// need the name.
#[cfg(test)]
mod tests_tcgeneric {
    pub(crate) fn written(_native: bool, _ll: &str) {}
    pub(crate) fn wasm_loads(_ll: &str, _wasm: &str) {}
}
pub use codegen::func::x87_test_plan;
// The forms the runtime steps for tc IR mode (codegen/tcir_steps.rs), included too: they are
// behind the runtime's `interp` feature, which brings the whole interpreter.
#[path = "../../runtime/src/interp/steppable.rs"]
#[allow(dead_code)]
mod steppable;
pub use codegen::{RUSTFMT, SSE32, Steps, TARGET, Target, check_ir_env};

/// tc --report-indirect (State::report_indirect).
pub static REPORT_INDIRECT: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);
pub use gather::{EntryPoint, Gather, IP};
use runtime::segofs;

#[derive(Default)]
pub struct DOSModule {
    pub is_com: bool,
    // initial register values
    pub psp_segment: u16,
    pub load_segment: u16,
    pub stack_segment: u16,
    pub stack_pointer: u16,
    pub entry_point: u16,
    pub code_memory: std::ops::Range<u32>,
}

#[derive(Default)]
pub struct WindowsModule {
    pub image_base: u32,
    pub entry_point: u32,
    pub code_memory: std::ops::Range<u32>,
    /// The sections inside `code_memory` that have neither the CODE nor the EXECUTE flag.
    /// `code_memory` runs from the first section that has one of them to the last, so data
    /// sections that lie between two code sections are inside it (Module::is_code).
    pub data_in_code: Vec<std::ops::Range<u32>>,
    /// What the file holds of the sections flagged as initialized data and not as code.
    pub initialized_data: Vec<std::ops::Range<u32>>,
    /// Tables of pointers inside the code: each run of three or more relocated dwords that
    /// follow one another 4 bytes apart, in address order (pointer_runs). An instruction has
    /// at most two 4-byte address fields (a displacement and an immediate, as in c7 05 disp32
    /// imm32) and its successor starts with an opcode byte, so a third relocated dword in a
    /// row is no instruction's operand: the run is data, an MSVC switch's jump table for
    /// one. A run may begin with the displacement of the instruction just before the table.
    pub pointer_tables: Vec<std::ops::Range<u32>>,
    /// The base relocation directory's bytes (page addresses and offsets, no pointers);
    /// empty when the image has none.
    pub reloc_dir: std::ops::Range<u32>,
    /// The image's headers as loaded: SizeOfHeaders bytes from the image base (the DOS stub,
    /// the PE headers and the section table: sizes, RVAs, a time stamp and a checksum, no
    /// pointers).
    pub headers: std::ops::Range<u32>,
    pub resources: Option<std::ops::Range<u32>>,
    pub imports: Vec<Import>,
    pub vtables: Vec<(String, u32)>,
    /// (dll, function) pairs the program may resolve through GetProcAddress.
    pub dynamic_exports: Vec<(String, String)>,
    /// Addresses of exported code.
    pub exports: Vec<u32>,
    /// Pointer values found through the relocation table that point into code, stored in
    /// code (instruction operands: weak candidates).
    pub reloc_pointers: Vec<u32>,
    /// The same, stored outside code (vtables, initializer tables): entry points.
    pub reloc_entries: Vec<u32>,
    /// Every relocated word whose value is in `code_memory`, in a data section or a pointer
    /// table there too: (address of the word, value), sorted. `reloc_pointers` and
    /// `reloc_entries` are the values alone, of those that may be code; the word's own
    /// address tells a switch table's entry (a label inside one function, reached by that
    /// function's own jump) from a pointer that names code from outside it (gather's `taken`).
    pub reloc_code: Vec<(u32, u32)>,
    /// The other relocated words, which name data: (address of the word, value), sorted.
    pub reloc_data: Vec<(u32, u32)>,
    /// Exported (name, address) pairs, and (ordinal, address) pairs.
    pub export_names: Vec<(String, u32)>,
    pub export_ordinals: Vec<(u32, u32)>,
    pub image_size: u32,
    pub is_dll: bool,
    /// Writable sections: code found there may be patched at run time (see codegen's
    /// self-modifying-code handling).
    pub writable: Vec<std::ops::Range<u32>>,
    /// A 32-bit DOS program (an LE image run under an emulated DOS extender, DOS/4GW): `int`,
    /// `in`, `out`, `iretd` and segment registers go to the runtime's DOS hooks (see
    /// runtime::dos).
    pub flat_dos: bool,
    /// flat_dos: the initial stack pointer.
    pub initial_esp: u32,
    /// 32 (PE32, i386) or 64 (PE32+, x86-64).
    pub bits: u32,
    /// x64: function starts from the exception directory (.pdata), entry points.
    pub func_starts: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Import {
    pub dll: String,
    pub func: String,
    /// address to write func_addr to
    pub iat_addr: u32,
    /// address of code/data
    pub addr: u32,
    /// when true, data, not code
    pub data: bool,
    /// Resolved to another module of the program (tc --layout): `addr` is the export's real
    /// address, not a builtin.
    pub module: bool,
}

pub enum Module {
    DOS(DOSModule),
    Windows(WindowsModule),
}

impl Module {
    // TODO: remove some of these methods as we untangle DOS vs Windows
    pub fn bitness(&self) -> u32 {
        match self {
            Module::DOS(_) => 16,
            Module::Windows(m) => m.bits,
        }
    }

    /// Suffix of the winapi wrapper a builtin call goes to: the stdcall stack convention for
    /// 32-bit code, the Win64 register convention for 64-bit (see win32/derive).
    pub fn builtin_suffix(&self) -> &'static str {
        if self.bitness() == 64 {
            "_win64"
        } else {
            "_stdcall"
        }
    }
    fn is_dos(&self) -> bool {
        matches!(self, Module::DOS(_))
    }
    fn is_windows(&self) -> bool {
        matches!(self, Module::Windows(_))
    }
    /// A flat 32-bit DOS program (WindowsModule::flat_dos).
    pub fn is_flat_dos(&self) -> bool {
        matches!(self, Module::Windows(m) if m.flat_dos)
    }
    pub fn segment_addressed(&self) -> bool {
        self.is_dos()
    }

    /// Whether this module's code can be translated in the requested mode: real-mode
    /// (segment-addressed) code uses real-mode IR (drop `--functions`); 32-bit Windows,
    /// flat DOS and 64-bit modules always use IR function mode.
    pub fn check_mode(&self, functions: bool) -> anyhow::Result<()> {
        if self.segment_addressed() && functions {
            anyhow::bail!("real-mode (16-bit) code does not take --functions: drop --functions");
        }
        Ok(())
    }

    pub fn local_addr(&self, addr: u32) -> IP {
        match self {
            Module::DOS(m) => IP::Seg((m.load_segment, addr as u16).into()),
            Module::Windows(_) => IP::Flat(addr),
        }
    }

    fn entry_point(&self) -> IP {
        let local = match self {
            Module::DOS(m) => m.entry_point as u32,
            Module::Windows(m) => m.entry_point,
        };
        self.local_addr(local)
    }

    fn image_base(&self) -> u32 {
        match self {
            Module::DOS(m) => segofs(m.psp_segment, 0),
            Module::Windows(m) => m.image_base,
        }
    }

    pub fn code_memory(&self) -> std::ops::Range<u32> {
        match self {
            Module::DOS(m) => m.code_memory.clone(),
            Module::Windows(m) => m.code_memory.clone(),
        }
    }

    /// Whether `addr` is in a data section that lies inside the code range
    /// (WindowsModule::data_in_code).
    pub fn in_data_section(&self, addr: u32) -> bool {
        match self {
            Module::DOS(_) => false,
            Module::Windows(m) => m.data_in_code.iter().any(|r| r.contains(&addr)),
        }
    }

    /// Whether `addr` is inside a table of relocated pointers in the code
    /// (WindowsModule::pointer_tables).
    pub fn in_pointer_table(&self, addr: u32) -> bool {
        match self {
            Module::DOS(_) => false,
            Module::Windows(m) => in_ranges(&m.pointer_tables, addr),
        }
    }

    /// Whether an address that a scan found (an immediate, a word in memory, a relocated
    /// pointer, a table's entry) may be code: it is in the code range, in no data section
    /// there and in no table of relocated pointers. The strings and constants of a data
    /// section between two code sections decode as instructions as readily as code does
    /// (deusex-web issue 2997), and so do a pointer table's bytes. What a call, a jump, an
    /// export or an entry point leads to is decoded wherever it is, since some old programs
    /// run code from their data sections: discovery asks this of scan hits only.
    pub fn is_code(&self, addr: u32) -> bool {
        self.code_memory().contains(&addr)
            && !self.in_data_section(addr)
            && !self.in_pointer_table(addr)
    }
}

/// Whether `addr` is in one of `ranges`, which are sorted and don't overlap.
pub(crate) fn in_ranges(ranges: &[std::ops::Range<u32>], addr: u32) -> bool {
    let k = ranges.partition_point(|r| r.end <= addr);
    ranges.get(k).is_some_and(|r| r.start <= addr)
}

/// The runs of three or more addresses in `relocated` (sorted, no duplicates) that follow one
/// another 4 bytes apart and lie in code: each as the range of its dwords
/// (WindowsModule::pointer_tables).
pub(crate) fn pointer_runs(
    relocated: &[u32],
    is_code: impl Fn(u32) -> bool,
) -> Vec<std::ops::Range<u32>> {
    let mut runs = Vec::new();
    let mut k = 0;
    while k < relocated.len() {
        let mut n = 1;
        while relocated.get(k + n) == Some(&relocated[k + n - 1].wrapping_add(4)) {
            n += 1;
        }
        let (first, last) = (relocated[k], relocated[k + n - 1]);
        if n >= 3 && is_code(first) && is_code(last.wrapping_add(3)) {
            runs.push(first..last.wrapping_add(4));
        }
        k += n;
    }
    runs
}

#[derive(Default)]
pub struct AddrInfo {
    pub name: String,
    pub is_extern: bool,
}

pub struct State {
    pub module: Module,
    pub mem: Memory,
    pub addr_info: HashMap<u32, AddrInfo>,
    pub blocks: HashMap<u32, Block>,
    pub report: gather::Report,
    /// Switch dispatch: jmp instruction address -> the blocks its jump table targets.
    pub jump_targets: HashMap<u32, Vec<u32>>,
    /// Jump-table dispatches in `jump_targets` whose target list is incomplete (trimmed against
    /// a suspected neighbour): their fallback exit to the dispatcher is reachable (H181/H182).
    pub incomplete_jumps: HashSet<u32>,
    /// Trimmed valid-code targets per incomplete jump-table dispatch (H215): kept enterable so
    /// real cases split off by `trim_adjacent_tables` dispatch to compiled code instead of the
    /// interpreter.
    pub trimmed_jump_targets: HashMap<u32, Vec<u32>>,
    /// tc --layout: the program this module is part of, and which module it is.
    pub layout: Option<(layout::Layout, usize)>,
    /// Blocks that must start functions, though code also falls or jumps into them (discovery's
    /// promoted scan hits; see gather).
    pub entries: Vec<u32>,
    /// tc IR mode: the instructions left to an interpreter step (codegen/tcir_steps.rs).
    pub ir_steps: Option<codegen::Steps>,
    /// Indirect call/jump address -> the code address discovery found it reaches (constflow; 0:
    /// an import, through a register loaded from its IAT slot).
    pub resolved_indirect: HashMap<u32, u32>,
    /// Blocks whose address is written down somewhere as a value (an export, a relocated word
    /// outside recognised jump tables, an immediate, a scan hit), sorted: what an indirect call
    /// or jump, a callback or an exception can enter from outside the block's function. See
    /// gather/taken.rs; function mode's kept-entry lists start from it (codegen/kept.rs).
    pub taken: Vec<u32>,
    /// Self-modifying code that rewrites instructions, not only their operands (see detect_smc):
    /// the sites, sorted by start.
    pub smc_sites: Vec<SmcSite>,
    /// tc --smc-sites-file: bytes seen in code at run time (address, bytes; a memory-dump diff
    /// of a run), for patches whose writer tc can't follow. They count as constant stores.
    pub smc_observed: Vec<(u32, Vec<u8>)>,
    /// A real-mode program's instructions (linear address ranges) whose immediates its own
    /// `cs:[abs]` stores rewrite (see detect_smc16); codegen reads those from memory.
    pub smc_writable16: Vec<std::ops::Range<u32>>,
    /// Real-mode branches (start addresses) whose target a store patches while codegen bakes
    /// the image's target: miscompiled when the store runs (issue 1765), warned about once each
    /// (detect_smc16; real-mode code has no sites, so no variant either).
    pub smc_baked_branches: Vec<u32>,
    /// Real-mode instructions whose opcode/ModRM/displacement/baked-immediate bytes a store
    /// rewrites (detect_smc16): real-mode IR emits byte-check guards (`EXIT_GUARD`) on these
    /// and hands off to `interp::real::run_real_miss` (#3095). Kept separate from `smc_sites`
    /// so Rust block mode's offset-keyed `smc_emit` is unaffected.
    pub smc_real_sites: Vec<SmcSite>,
    /// (store, target) pairs already warned about as holding no translated code: detect_smc
    /// runs twice with --functions (the 2nd gather), and warns once.
    pub smc_warned_stores: Vec<(u32, u32)>,
    /// Flat-DOS Mode X (`tc --vga-planar`, `TC_VGA_PLANAR=1`, issue #2852): emit cold VGA planar
    /// window guards in IR mode and emit `ir_mode_check!(dos planar ABI)`.
    pub vga_planar: bool,
    /// Turn any IR-refused function into a build error (`tc --strict-ir`, `TC_IR_STRICT=1`, F1/R4)
    /// instead of emitting an interpreter fallback wrapper.
    pub strict_ir: bool,
}

/// Instructions the program rewrites, not only in their operands: a store hits an opcode,
/// prefix, ModRM or SIB byte (System Shock's u/v setup turns `imul esi; dec edx` into
/// `shl eax, N`; Build's mappers swap the registers of their ModRM bytes). Codegen emits one
/// translation per byte string in `variants`, picked at run time by the bytes that decide
/// the instruction (opcode, prefix, ModRM, SIB; operands are read from memory anyway), and
/// interprets the site for any other bytes.
#[derive(Debug, Clone, PartialEq)]
pub struct SmcSite {
    /// [start, end): whole instructions in every variant.
    pub start: u32,
    pub end: u32,
    /// The bytes of [start, end): the original first, then each one the program's constant
    /// stores (or tc --smc-sites-file) make.
    pub variants: Vec<Vec<u8>>,
}

impl Default for State {
    fn default() -> Self {
        Self {
            module: Module::DOS(DOSModule::default()),
            mem: Default::default(),
            addr_info: Default::default(),
            blocks: Default::default(),
            report: Default::default(),
            jump_targets: Default::default(),
            incomplete_jumps: Default::default(),
            trimmed_jump_targets: Default::default(),
            layout: None,
            entries: Default::default(),
            ir_steps: None,
            resolved_indirect: Default::default(),
            taken: Default::default(),
            smc_sites: Default::default(),
            smc_observed: Default::default(),
            smc_writable16: Default::default(),
            smc_baked_branches: Default::default(),
            smc_real_sites: Default::default(),
            smc_warned_stores: Default::default(),
            vga_planar: false,
            strict_ir: false,
        }
    }
}

pub struct Instr {
    pub ip: IP,
    pub iced: iced_x86::Instruction,
    pub hint: Option<String>,
}

impl Instr {
    pub fn next_ip(&self) -> IP {
        self.ip.with_local(self.iced.next_ip32())
    }
}

pub struct Block {
    name: Option<String>,
    ty: BlockType,
}

pub enum BlockType {
    Instrs(Vec<Instr>),
    /// A builtin, by its full wrapper name ("dll::func_stdcall" or "dll::func_win64").
    Stdcall(String),
    Extern(u32), // TODO: use ip instead
}

impl Block {
    pub fn name(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match &self.ty {
            BlockType::Instrs(instrs) => match instrs[0].ip {
                IP::Flat(addr) => format!("x{:x}", addr),
                IP::Seg(addr) => format!("x{:04x}_{:04x}", addr.seg, addr.ofs),
            },
            BlockType::Stdcall(func) => func.clone(),
            BlockType::Extern(ip) => format!("x{:x}", ip),
        }
    }
}

pub fn write_if_changed(path: &str, contents: &[u8]) -> anyhow::Result<()> {
    let existing = std::fs::read(&path).unwrap_or_default();
    if existing != contents {
        std::fs::write(path, contents)?;
    }
    Ok(())
}

impl State {
    pub fn load_symbols(&mut self, csv: impl std::io::Read) -> anyhow::Result<()> {
        let mut rdr = csv::Reader::from_reader(csv);
        for result in rdr.records() {
            let record = result?;
            let name = &record[0];
            if name.starts_with("FUN_") {
                continue;
            }
            let addr = &record[1];
            if !addr.starts_with('0') {
                continue;
            }
            let addr = u32::from_str_radix(&addr, 16)
                .map_err(|err| anyhow::anyhow!(format!("{addr:?}: {err}")))?;
            self.addr_info.insert(
                addr,
                AddrInfo {
                    name: name.to_string(),
                    is_extern: false,
                },
            );
        }
        Ok(())
    }

    /// For any dll used by the module, reserve executable-memory addresses for
    /// the things it can't import statically: COM vtable entries, and the
    /// functions it may look up through GetProcAddress.
    fn add_vtables(&mut self) {
        let Module::Windows(module) = &mut self.module else {
            unreachable!()
        };
        let slot = module.bits / 8; // pointer size
        let mut addr = 0; // only set up if vtables are needd
        for (dll, vtables) in [
            ("ddraw", winapi::ddraw::VTABLES.as_slice()),
            ("dsound", winapi::dsound::VTABLES.as_slice()),
            ("dinput", winapi::dinput::VTABLES.as_slice()),
        ] {
            // In a program (--layout), winapi builds COM vtables at run time from the
            // methods' builtin addresses, registered as dynamic exports (DYNAMIC_EXPORTS).
            if self.layout.is_some() || !module.imports.iter().any(|imp| imp.dll == dll) {
                continue;
            }
            if addr == 0 {
                addr = self.mem.mappings.alloc("vtables".into(), 0x1000);
                assert!(addr != 0);
            }
            for (interface, entries) in vtables {
                module.vtables.push((format!("{dll}::{interface}"), addr));
                for func in entries.iter() {
                    module.imports.push(Import {
                        dll: dll.to_string(),
                        func: format!("{interface}::{func}"),
                        iat_addr: addr,
                        addr: 0,
                        data: false,
                        module: false,
                    });
                    addr += slot;
                }
            }
        }

        // Extern modules' too (winapi::dynamic_exports), after winapi's own; then a layer's
        // (the layout's `layer` lines, see layout::Layer), one function at a time.
        let layer: Vec<(&str, [&str; 1])> = match &self.layout {
            Some((l, _)) => l.layer.dynamic_exports().map(|(d, f)| (d, [f])).collect(),
            None => Vec::new(),
        };
        let all = winapi::dynamic_exports()
            .map(|(dll, funcs)| (dll, funcs))
            .chain(layer.iter().map(|(dll, f)| (*dll, f.as_slice())));
        for (i, (dll, funcs)) in all.enumerate() {
            let dll = &dll;
            if !module.imports.iter().any(|imp| imp.dll == *dll) {
                continue;
            }
            // Extern modules' and layers' lists come after winapi's own.
            let is_extern = i >= winapi::DYNAMIC_EXPORTS.len();
            // Extern modules are for programs (--layout) only (doc/extern-builtins.md).
            if is_extern && self.layout.is_none() {
                continue;
            }
            for func in funcs.iter() {
                // In a program, only what Layout::load numbered has a builtin address: not the
                // dynamic exports of a DLL that is one of the program's modules, or that the
                // program imports only data from.
                if let Some((l, _)) = &self.layout {
                    if !l
                        .builtins
                        .contains_key(&(dll.to_string(), func.to_string()))
                    {
                        continue;
                    }
                }
                // An extern module standing in for a winapi DLL may repeat its names.
                if is_extern
                    && module
                        .dynamic_exports
                        .iter()
                        .any(|(d, f)| d == dll && f == func)
                {
                    continue;
                }
                module
                    .dynamic_exports
                    .push((dll.to_string(), func.to_string()));
                // A function already imported statically has an address
                // already; only the rest need one reserved.
                if module
                    .imports
                    .iter()
                    .any(|imp| imp.dll == *dll && imp.func == *func)
                {
                    continue;
                }
                if addr == 0 {
                    addr = match &self.layout {
                        Some((l, i)) => l.modules[*i].extra_page(),
                        None => self.mem.mappings.alloc("vtables".into(), 0x1000),
                    };
                    assert!(addr != 0);
                }
                module.imports.push(Import {
                    dll: dll.to_string(),
                    func: func.to_string(),
                    iat_addr: addr,
                    addr: 0,
                    data: false,
                    module: false,
                });
                addr += slot;
            }
        }
    }

    /// Store an address in a pointer-sized slot (an IAT entry): 8 bytes in a 64-bit image,
    /// where addresses stay below 4 GB.
    fn write_slot(mem: &mut Memory, bits: u32, at: u32, addr: u32) {
        if bits == 64 {
            mem.write::<u64>(at, addr as u64);
        } else {
            mem.write::<u32>(at, addr);
        }
    }

    /// Fill the IAT: builtins get their synthetic addresses. Data imports stay 0 until the
    /// loader binds them (codegen registers them, see winapi's data_imports).
    fn write_iat(&mut self) {
        let Module::Windows(module) = &mut self.module else {
            unreachable!()
        };
        let mut func_addr = 0xfafbfc00;
        for import in module.imports.iter_mut() {
            if import.iat_addr == 0 {
                panic!("{import:#x?}");
            }
            if let Some((l, _)) = &self.layout {
                if !import.module && !import.data && import.addr == 0 {
                    // Dynamic exports added after apply_layout.
                    import.addr = *l
                        .builtins
                        .get(&(import.dll.clone(), import.func.clone()))
                        .unwrap_or_else(|| {
                            panic!(
                                "{}!{}: no builtin address in the layout",
                                import.dll, import.func
                            )
                        });
                }
            } else if !import.data {
                import.addr = func_addr;
                func_addr += 1;
            }
            Self::write_slot(&mut self.mem, module.bits, import.iat_addr, import.addr);
        }
    }

    /// tc --layout: resolve imports from the program's other modules to their export
    /// addresses, and give the rest (builtins) their program-wide addresses.
    pub fn apply_layout(&mut self) -> anyhow::Result<()> {
        let Some((l, me)) = &self.layout else {
            return Ok(());
        };
        // The page after the image holds dynamic-export slots.
        self.mem
            .reserve("imports".into(), l.modules[*me].extra_page(), 0x1000);
        let Module::Windows(module) = &mut self.module else {
            return Ok(());
        };
        for imp in module.imports.iter_mut() {
            if l.module(&imp.dll).is_some() && !layout::is_intrinsic(&imp.dll, &imp.func) {
                imp.addr = l.resolve(&imp.dll, &imp.func).ok_or_else(|| {
                    anyhow::anyhow!("import {}!{} not exported by the module", imp.dll, imp.func)
                })?;
                imp.module = true;
                imp.data = false;
            } else if !imp.data {
                imp.addr = l.builtins[&(imp.dll.clone(), imp.func.clone())];
            }
        }
        Ok(())
    }

    /// Point every import at a generated stub (see tc --stub-imports), or with `available`,
    /// only those winapi doesn't provide ("dll::func" names, see tc --builtins).
    pub fn stub_imports(&mut self, available: Option<&std::collections::HashSet<String>>) {
        let Module::Windows(module) = &mut self.module else {
            return;
        };
        for imp in module.imports.iter_mut() {
            if imp.data || imp.module {
                continue;
            }
            if available.is_some_and(|a| a.contains(&format!("{}::{}", imp.dll, imp.func))) {
                continue;
            }
            let clean: String = format!("{}__{}", imp.dll, imp.func)
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect();
            imp.func = clean;
            imp.dll = "stub_imports".into();
        }
    }

    /// Give every import (and dynamic export) its IAT entry. With `stub`, first point imports
    /// at generated stubs as `stub_imports` does: dynamic exports included, so a function
    /// winapi lacks that a program could look up (GetProcAddress) is a stub too.
    pub fn init_imports(&mut self, stub: Option<Option<&std::collections::HashSet<String>>>) {
        if matches!(self.module, Module::Windows(_)) {
            self.add_vtables();
            if let Some(available) = stub {
                self.stub_imports(available);
            }
            self.write_iat();
        }
    }

    /// Install externs for ambient addresses that make system calls.
    pub fn init_system_hooks(&mut self) {
        match &self.module {
            Module::DOS(m) => {
                if m.is_com {
                    // A .COM program starts with CS = SS = PSP and 0x0000 at SS:FFFE, so a
                    // plain `ret` returns to PSP:0000 (where DOS puts `int 20h`). Route it to
                    // `::dos::com_exit` (which calls `flat::exit(0)`, matching `int 20h`; H549),
                    // using the absolute crate path because generated.rs has `use runtime::*`,
                    // which brings `runtime::dos` into scope.
                    let psp_zero = runtime::segofs(m.psp_segment, 0);
                    self.addr_info.insert(
                        psp_zero,
                        AddrInfo {
                            name: "::dos::com_exit".into(),
                            is_extern: true,
                        },
                    );
                }
            }
            Module::Windows(_) => {}
        }
    }

    pub fn gather(&mut self, gather: Gather) {
        let (
            blocks,
            report,
            jump_targets,
            incomplete_jumps,
            trimmed_jump_targets,
            entries,
            resolved,
            taken,
        ) = gather.run(self);
        self.entries = entries;
        self.taken = taken;
        self.resolved_indirect = resolved;
        self.blocks = blocks;
        self.report = report;
        self.jump_targets = jump_targets;
        self.incomplete_jumps = incomplete_jumps;
        self.trimmed_jump_targets = trimmed_jump_targets;
    }

    /// tc --report-indirect: write `<out>/indirect.txt`, the indirect calls and jumps whose
    /// targets discovery didn't resolve (not an import's IAT slot, not a recognized jump table,
    /// not a constant constflow followed): the residual that run-time dispatch, the
    /// interpreter fallback and coverage runs must cover. One line each: address and
    /// instruction; counts at the top.
    fn report_indirect(&self, out_dir: &str) -> anyhow::Result<()> {
        use iced_x86::FlowControl;
        let mut sites: Vec<(u32, String)> = Vec::new();
        let (mut calls, mut jumps, mut resolved) = (0, 0, 0);
        for block in self.blocks.values() {
            let BlockType::Instrs(instrs) = &block.ty else {
                continue;
            };
            for i in instrs {
                let kind = match i.iced.flow_control() {
                    FlowControl::IndirectCall => "call",
                    FlowControl::IndirectBranch => "jump",
                    _ => continue,
                };
                let addr = i.ip.to_addr();
                if i.hint.is_some()
                    || self.jump_targets.contains_key(&addr)
                    || self.resolved_indirect.contains_key(&addr)
                {
                    resolved += 1;
                    continue;
                }
                if kind == "call" {
                    calls += 1
                } else {
                    jumps += 1
                }
                sites.push((addr, i.iced.to_string()));
            }
        }
        sites.sort();
        sites.dedup();
        let mut out = format!(
            "# unresolved indirect: {calls} calls, {jumps} jumps ({resolved} resolved statically)\n"
        );
        for (addr, text) in &sites {
            out.push_str(&format!("{addr:08x} {text}\n"));
        }
        std::fs::create_dir_all(out_dir)?;
        write_if_changed(&format!("{out_dir}/indirect.txt"), out.as_bytes())?;
        log::info!(
            "indirect: {calls} calls and {jumps} jumps unresolved, {resolved} resolved (see {out_dir}/indirect.txt)"
        );
        Ok(())
    }

    /// TC_BLOCKS_OUT=<path>: write every discovered block as "start end" (hex, end
    /// exclusive), to compare static discovery with addresses seen executing.
    fn dump_blocks(&self) {
        let Some(path) = std::env::var_os("TC_BLOCKS_OUT") else {
            return;
        };
        let mut out = String::new();
        let mut v: Vec<(u32, u32)> = self
            .blocks
            .values()
            .filter_map(|b| match &b.ty {
                BlockType::Instrs(i) => {
                    Some((i[0].ip.to_addr(), i.last().unwrap().next_ip().to_addr()))
                }
                _ => None,
            })
            .collect();
        v.sort();
        for (a, b) in v {
            out.push_str(&format!("{a:x} {b:x}\n"));
        }
        let _ = std::fs::write(path, out);
    }

    /// The targets of patched branches (smc_branch_retarget) that discovery didn't decode:
    /// candidates for another gather pass (main.rs, function mode), so the variant goes to
    /// translated code. Runs detect_smc (generate runs it again).
    pub fn smc_missing_targets(&mut self) -> Vec<u32> {
        self.detect_smc();
        self.smc_retargets()
            .into_iter()
            .map(|(_, t)| t)
            .filter(|t| !self.blocks.contains_key(t))
            .collect()
    }

    /// Function mode: a patched branch's other targets that discovery decoded become its edges
    /// (jump_targets, which func::edges reads), so the variant reaches them through goto.
    pub(crate) fn add_smc_retarget_edges(&mut self) {
        for (b, t) in self.smc_retargets() {
            if self.blocks.contains_key(&t) {
                let v = self.jump_targets.entry(b).or_default();
                if !v.contains(&t) {
                    v.push(t);
                }
            }
        }
    }

    /// Each patched branch's other targets (smc_branch_retarget) among the sites detect_smc
    /// found, as (branch, target), sorted.
    fn smc_retargets(&self) -> Vec<(u32, u32)> {
        // Real mode makes no SmcSites (detect_smc16).
        if matches!(self.module, Module::DOS(_)) {
            return Vec::new();
        }
        let bits = self.module.bitness();
        let mut v: Vec<(u32, u32)> = self
            .smc_sites
            .iter()
            .flat_map(|s| {
                s.variants[1..]
                    .iter()
                    .filter_map(|b| smc_branch_retarget(&s.variants[0], b, s.start, bits))
                    .map(|t| (s.start, t))
            })
            .collect();
        v.sort();
        v.dedup();
        v
    }

    /// Self-modifying code in a flat DOS program, or in a PE module the layout marks `smc`:
    /// instructions that store to a fixed address inside code (Build's A.ASM writes shift counts
    /// and table addresses into the operands of its inner loops; the Dark Engine VirtualProtects
    /// its .text and patches `0xdeadbeef` placeholders in its texture mappers) patch the
    /// instruction there. Those patched instructions join the module's `writable` ranges, whose
    /// displacements and immediates codegen reads from memory at run time.
    fn detect_smc(&mut self) {
        if matches!(self.module, Module::DOS(_)) {
            self.detect_smc16();
            return;
        }
        let opted_in = self.layout.as_ref().is_some_and(|(l, i)| l.modules[*i].smc);
        let Module::Windows(m) = &mut self.module else {
            return;
        };
        if !m.flat_dos && !opted_in {
            return;
        }
        let code = m.code_memory.clone();
        let mut info = iced_x86::InstructionInfoFactory::new();
        let mut targets = Vec::new();
        // Constant stores into code: (address, the bytes stored).
        let mut stored: Vec<(u32, Vec<u8>)> = Vec::new();
        let mut instrs: Vec<(u32, u32)> = Vec::new();
        for b in self.blocks.values() {
            let BlockType::Instrs(is) = &b.ty else {
                continue;
            };
            // Registers holding a constant from `mov r32, imm32` earlier in the block: AudioLib's
            // mixers patch themselves through one (`mov eax, OFFSET apatch1+4; mov [eax], ebx`).
            let mut consts: HashMap<iced_x86::Register, u32> = HashMap::new();
            for i in is {
                let x = &i.iced;
                instrs.push((x.ip32(), x.next_ip32()));
                let base_const = match x.memory_base() {
                    iced_x86::Register::None => Some(0),
                    r => consts.get(&r).copied(),
                };
                let mem_ok = base_const.is_some() && x.memory_index() == iced_x86::Register::None;
                if mem_ok {
                    for mem in info.info(x).used_memory() {
                        let writes = matches!(
                            mem.access(),
                            iced_x86::OpAccess::Write
                                | iced_x86::OpAccess::ReadWrite
                                | iced_x86::OpAccess::CondWrite
                                | iced_x86::OpAccess::ReadCondWrite
                        );
                        let at = (mem.displacement() as u32).wrapping_add(base_const.unwrap());
                        if writes && code.contains(&at) {
                            let size = mem.memory_size().size() as u32;
                            targets.push((at, size, x.ip32()));
                            // `mov [abs], imm`: the bytes it stores.
                            if x.mnemonic() == iced_x86::Mnemonic::Mov
                                && x.op_count() == 2
                                && matches!(
                                    x.op1_kind(),
                                    iced_x86::OpKind::Immediate8
                                        | iced_x86::OpKind::Immediate16
                                        | iced_x86::OpKind::Immediate32
                                )
                                && size <= 4
                            {
                                let v = (x.immediate(1) as u32).to_le_bytes();
                                stored.push((at, v[..size as usize].to_vec()));
                            }
                            // `mov [abs], r` of a register holding a constant (Thief II's
                            // `mov al, 0B0h; mov ds:[569ECFh], al` retargets a jg).
                            if x.mnemonic() == iced_x86::Mnemonic::Mov
                                && x.op_count() == 2
                                && x.op1_kind() == iced_x86::OpKind::Register
                                && size <= 4
                                && let Some(&c) = consts.get(&x.op1_register())
                            {
                                let v = c.to_le_bytes();
                                stored.push((at, v[..size as usize].to_vec()));
                            }
                        }
                    }
                }
                // A placeholder operand: the code patches it at run time through an address tc
                // can't follow (System Shock's texture mappers, issue 1517).
                if placeholder_operand(x) {
                    targets.push((x.ip32(), x.len() as u32, x.ip32()));
                }
                // Track constants (in 32-, 16- or 8-bit registers, keyed by the register): a mov
                // of an immediate sets one; any other write to the register's family forgets it.
                let set_const = x.mnemonic() == iced_x86::Mnemonic::Mov
                    && x.op0_kind() == iced_x86::OpKind::Register
                    && x.op0_register().is_gpr()
                    && x.op0_register().size() <= 4
                    && matches!(
                        x.op1_kind(),
                        iced_x86::OpKind::Immediate8
                            | iced_x86::OpKind::Immediate16
                            | iced_x86::OpKind::Immediate32
                    );
                for u in info.info(x).used_registers() {
                    if !matches!(
                        u.access(),
                        iced_x86::OpAccess::Read | iced_x86::OpAccess::CondRead
                    ) {
                        let w = u.register().full_register32();
                        consts.retain(|r, _| r.full_register32() != w);
                    }
                }
                if set_const {
                    consts.insert(x.op0_register(), x.immediate(1) as u32);
                }
            }
        }
        // Code tc hasn't found (yet) may patch too: A.ASM's setup routines, reached through
        // pointers, store the shift counts and table addresses of found inner loops. A byte
        // scan for `mov [abs32], reg` (88/89 with ModRM disp32, A2/A3 moffs, C6/C7 imm) whose
        // address lies in code finds them; a false match only makes an instruction read its
        // operands from memory.
        let bytes = self.mem.slice(code.start, code.end - code.start).to_vec();
        let mut scanned = Vec::new();
        let rd =
            |i: usize| u32::from_le_bytes([bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]);
        for i in 0..bytes.len().saturating_sub(10) {
            let (op, modrm) = (bytes[i], bytes[i + 1]);
            // An operand-size prefix (66h) makes the store a word.
            let word = i > 0 && bytes[i - 1] == 0x66;
            let (at, size) = match op {
                0x88 | 0x89 | 0xc6 | 0xc7 if modrm & 0xc7 == 0x05 => {
                    let size = match (op & 1, word) {
                        (0, _) => 1,
                        (_, true) => 2,
                        _ => 4,
                    };
                    (rd(i + 2), size)
                }
                0xa2 | 0xa3 => (rd(i + 1), if op == 0xa2 { 1 } else { 4 }),
                _ => continue,
            };
            let from = code.start + i as u32;
            if code.contains(&at) && (at as i64 - from as i64).abs() < 0x1_0000 {
                scanned.push((at, size, from));
                // mov [abs], imm (C6/C7 /0): the immediate follows the address.
                if matches!(op, 0xc6 | 0xc7) && modrm & 0x38 == 0 {
                    if let Some(imm) = bytes.get(i + 6..i + 6 + size as usize) {
                        stored.push((at, imm.to_vec()));
                    }
                }
            }
        }
        let found = targets.len();
        targets.extend(scanned);
        // Bytes a run saw (tc --smc-sites-file) are stores too, of constants.
        for (at, b) in &self.smc_observed {
            if code.contains(at) {
                targets.push((*at, b.len() as u32, *at));
                stored.push((*at, b.clone()));
            }
        }
        instrs.sort();
        instrs.dedup();
        // Patch tables (issue 2573): Quake's R_Surf8Patch writes the colormap into its block
        // loops through a table of operand addresses (`LPatchTable8: dd LBPatch0-4, ...`;
        // `mov edx, [ebx]; mov [edx], eax`), which none of the store scans above can follow.
        let image = m.image_base as usize
            ..(m.image_base as usize + m.image_size as usize).min(self.mem.bytes.len());
        let table = patch_table_targets(
            &bytes,
            code.start,
            &instrs,
            self.mem.bytes.get(image.clone()).unwrap_or(&[]),
            image.start as u32,
            if m.bits == 64 { 64 } else { 32 },
        );
        // Each instruction only the table marks reads its operands from memory from now on
        // (a data word that merely equals an operand's address costs that read, nothing else).
        let other: HashSet<(u32, u32)> = targets
            .iter()
            .flat_map(|&(at, size, _)| overlapped(&instrs, at, size))
            .collect();
        let only: HashSet<(u32, u32)> = table
            .iter()
            .flat_map(|&(at, size, _)| overlapped(&instrs, at, size))
            .filter(|r| !other.contains(r))
            .collect();
        let mut listed: Vec<u32> = only.iter().map(|&(start, _)| start).collect();
        listed.sort();
        let listed: Vec<String> = listed.iter().take(64).map(|a| format!("{a:x}")).collect();
        log::info!(
            "smc: {} patch-table entries, {} instructions no other scan marks: {}",
            table.len(),
            only.len(),
            listed.join(" ")
        );
        targets.extend(table);
        let hits: Vec<(u32, u32)> = targets.iter().map(|&(at, size, _)| (at, size)).collect();
        self.smc_sites = smc_sites(
            &bytes,
            code.start,
            &instrs,
            &hits,
            &stored,
            if m.bits == 64 { 64 } else { 32 },
        );
        let variants: usize = self.smc_sites.iter().map(|s| s.variants.len() - 1).sum();
        log::info!(
            "smc: {} rewritten instruction sites, {variants} variants",
            self.smc_sites.len()
        );
        let mut ranges: Vec<std::ops::Range<u32>> =
            self.smc_sites.iter().map(|s| s.start..s.end).collect();
        for (k, (at, size, from)) in targets.into_iter().enumerate() {
            let hit = overlapped(&instrs, at, size);
            if hit.is_empty() && k < found && !self.smc_warned_stores.contains(&(from, at)) {
                log::warn!("smc: store at {from:x} to {at:x}, which holds no translated code");
                self.smc_warned_stores.push((from, at));
            }
            for (start, end) in hit {
                ranges.push(start..end);
            }
        }
        ranges.sort_by_key(|r| r.start);
        ranges.dedup();
        log::info!("smc: {} patched instructions", ranges.len());
        if m.flat_dos {
            m.writable = ranges;
        } else {
            // A PE module's writable sections stay writable (code found there may be patched).
            // detect_smc may run twice (smc_missing_targets, then generate): no duplicates.
            m.writable.extend(ranges);
            m.writable.sort_by_key(|r| (r.start, r.end));
            m.writable.dedup();
        }
    }

    /// Self-modifying real-mode code: a constant-offset store through cs (`mov byte ptr
    /// cs:[701Dh],3`; Fate of Atlantis's image decoders set the shift count and mask of their
    /// unpack loops to 4/0Fh or 3/07h) into a translated instruction of the code. A hit on an
    /// immediate makes codegen read that immediate from memory (smc_writable16); a hit on any
    /// other byte (opcode, ModRM, displacement) stays baked and is logged (issue 1597).
    fn detect_smc16(&mut self) {
        let code = self.module.code_memory();
        let mut instrs: Vec<(u32, u32)> = Vec::new();
        // (linear target, size, writer's address)
        let mut targets: Vec<(u32, u32, IP)> = Vec::new();
        let mut info = iced_x86::InstructionInfoFactory::new();
        for b in self.blocks.values() {
            let BlockType::Instrs(is) = &b.ty else {
                continue;
            };
            for i in is {
                let x = &i.iced;
                let IP::Seg(addr) = i.ip else {
                    continue;
                };
                let lin = i.ip.to_addr();
                instrs.push((lin, lin + x.len() as u32));
                if x.memory_segment() != iced_x86::Register::CS
                    || x.memory_base() != iced_x86::Register::None
                    || x.memory_index() != iced_x86::Register::None
                {
                    continue;
                }
                for mem in info.info(x).used_memory() {
                    let writes = matches!(
                        mem.access(),
                        iced_x86::OpAccess::Write
                            | iced_x86::OpAccess::ReadWrite
                            | iced_x86::OpAccess::CondWrite
                            | iced_x86::OpAccess::ReadCondWrite
                    );
                    let at = runtime::SegOfs::new(addr.seg, mem.displacement() as u16).abs();
                    if writes && code.contains(&at) {
                        targets.push((at, mem.memory_size().size() as u32, i.ip));
                    }
                }
            }
        }
        instrs.sort();
        instrs.dedup();
        let mut ranges = Vec::new();
        let mut site_spans: Vec<(u32, u32)> = Vec::new();
        let mut warned_imm: HashSet<u32> = HashSet::new();
        let mut warned_other: HashSet<u32> = HashSet::new();
        for (at, size, from) in targets {
            for (start, end) in overlapped(&instrs, at, size) {
                let bytes = self.mem.slice(start, end - start);
                let mut d =
                    iced_x86::Decoder::with_ip(16, bytes, 0, iced_x86::DecoderOptions::NONE);
                let x = d.decode();
                let co = d.get_constant_offsets(&x);
                // Only immediates codegen reads (smc_imm_read): a store into another (a branch's
                // target, enter's level, aam/aad's base) is guarded in IR mode and warned about.
                let read = smc_imm_read(&x, true);
                let in_imm = |a: u32| {
                    let o = (a - start) as usize;
                    co.has_immediate()
                        && (co.immediate_offset()..co.immediate_offset() + co.immediate_size())
                            .contains(&o)
                };
                let imm = |a: u32| read && in_imm(a);
                let hit = at.max(start)..(at + size).min(end);
                if hit.clone().all(imm) {
                    ranges.push(start..end);
                } else {
                    site_spans.push((start, end));
                    if smc_hits_branch_target(bytes, start, 16, at, size) {
                        if !self.smc_baked_branches.contains(&start) {
                            log::warn!(
                                "smc: MISCOMPILE: real-mode store at {from} patches the target of \
                                 the branch at {start:x}, translated with the image's target (issue \
                                 1765)"
                            );
                            self.smc_baked_branches.push(start);
                        }
                    } else if hit.clone().any(in_imm) {
                        if warned_imm.insert(start) {
                            log::warn!(
                                "smc: MISCOMPILE: real-mode store at {from} patches baked immediate \
                                 of {start:x} ({x}); IR mode guards it for run_real_miss (#2982)"
                            );
                        }
                    } else if warned_other.insert(start) {
                        log::warn!(
                            "smc: real-mode store at {from} rewrites {start:x} ({x}) beyond its \
                             immediate: translated as the image has it"
                        );
                    }
                }
            }
        }
        ranges.sort_by_key(|r| r.start);
        ranges.dedup();
        site_spans.sort();
        site_spans.dedup();
        self.smc_real_sites = site_spans
            .into_iter()
            .map(|(start, end)| SmcSite {
                start,
                end,
                variants: vec![self.mem.slice(start, end - start).to_vec()],
            })
            .collect();
        log::info!(
            "smc: {} real-mode instructions with patched immediates, {} guarded real-mode SMC sites",
            ranges.len(),
            self.smc_real_sites.len()
        );
        self.smc_writable16 = ranges;
    }

    pub fn generate(
        mut self,
        trace: bool,
        functions: bool,
        abi_trust: bool,
        out_dir: &str,
    ) -> anyhow::Result<()> {
        self.module.check_mode(functions)?;
        self.dump_blocks();
        self.detect_smc();
        if !self.module.segment_addressed() {
            self.add_smc_retarget_edges();
        }
        if REPORT_INDIRECT.load(std::sync::atomic::Ordering::Relaxed) {
            self.report_indirect(out_dir)?;
        }
        let mut codegen = codegen::CodeGen::new(&mut self, trace, functions, abi_trust);
        codegen.gen_file(out_dir)?;

        let data_dir = format!("{out_dir}/data");
        std::fs::create_dir_all(&data_dir)?;
        for map in self.mem.mappings.vec().iter() {
            let buf = self.mem.slice(map.addr, map.size);
            if buf.iter().all(|&b| b == 0) {
                continue;
            }
            write_if_changed(&format!("{out_dir}/data/{:08x}.raw", map.addr), buf)?;
        }

        let mut report = self.report;
        report.name = out_dir.to_string();
        let report_path = format!("{out_dir}/report.html");
        write_if_changed(&report_path, report.to_html().as_bytes())?;

        fn link_path(path: &str) -> String {
            let abs_path = std::env::current_dir()
                .unwrap()
                .join(path)
                .to_string_lossy()
                .to_string();
            format!("\x1b]8;;file://{abs_path}\x1b\\{path}\x1b]8;;\x1b\\")
        }

        println!(
            "generated in {out_dir}; report in {link}",
            link = link_path(&report_path),
        );

        Ok(())
    }
}

/// Addresses that must be function entries (tc --entry-points-file with --force-entries; see
/// func::FORCED_ENTRIES).
pub fn set_forced_entries(addrs: Vec<u32>) {
    let _ = codegen::func::FORCED_ENTRIES.set(addrs);
}

/// The decoded instructions (start, end), sorted by start, that a store of `size` bytes at
/// `at` overlaps. Decodes may overlap one another (code reached at different offsets), so
/// `end` isn't sorted: every instruction starting within the longest instruction (15 bytes)
/// before `at` is a candidate.
fn overlapped(instrs: &[(u32, u32)], at: u32, size: u32) -> Vec<(u32, u32)> {
    let first = instrs.partition_point(|&(start, _)| start.saturating_add(15) <= at);
    instrs[first..]
        .iter()
        .take_while(|&&(start, _)| start < at + size)
        .filter(|&&(_, end)| end > at)
        .copied()
        .collect()
}

/// Which bytes of the instructions in `bytes` (decoded from `ip`) decide what they do: every
/// byte but the displacements and immediates that patched code reads from guest memory (codegen
/// smc_offsets), so only these bytes need checking: prefixes, opcode, ModRM, SIB, and the
/// operands a generator bakes (a 16-bit address form's displacement; smc_imm_read's exceptions).
pub fn smc_fixed_bytes(bytes: &[u8], ip: u32, bits: u32) -> Vec<bool> {
    let mut fixed = vec![true; bytes.len()];
    let mut d = iced_x86::Decoder::with_ip(bits, bytes, ip as u64, iced_x86::DecoderOptions::NONE);
    while d.can_decode() {
        let at = (d.ip() as u32 - ip) as usize;
        let x = d.decode();
        let co = d.get_constant_offsets(&x);
        let mut clear = |o: usize, n: usize| {
            for f in fixed.iter_mut().skip(at + o).take(n) {
                *f = false;
            }
        };
        // Codegen reads a 4-byte displacement and a sign-extended 1-byte one (codegen/mod.rs's
        // addr_offset; the IR's front.rs ea_offset), of a 32-bit address form. A 16-bit form (a
        // 67h prefix in 32-bit code) is baked, so its bytes stay fixed (issue 2574): a 2-byte
        // displacement by both, and a 1-byte one where it is used at all (a flat DOS program's
        // addr16_offset takes the image's; the IR has no 16-bit base or index register).
        let form16 = x.memory_base().size() == 2 || x.memory_index().size() == 2;
        if co.has_displacement() && matches!(co.displacement_size(), 1 | 4) && !form16 {
            clear(co.displacement_offset(), co.displacement_size());
        }
        if co.has_immediate() && smc_imm_read(&x, false) {
            clear(co.immediate_offset(), co.immediate_size());
        }
    }
    fixed
}

/// The patch-table entries in `data` (at `data_base`; the code range in it skipped) as
/// (operand address, operand size, entry address): each 4-aligned word that holds the address
/// of a 32-bit displacement or immediate of one of `instrs` (decoded from `code`, at
/// `code_base`). Pointers to code (jump tables, vtables, callbacks) hold instruction starts, so
/// a word holding the address of an operand inside an instruction is a table the program
/// patches that operand through. An address that is also an instruction start (another decode
/// at an overlapping offset) doesn't count. A table lists several operands, so only runs of two
/// or more consecutive matching words count: a lone word that equals an operand's address is
/// chance (THIEF.EXE has 32 such words, text and tables in .data, none next to another;
/// qbench_asm's 48 entries are consecutive). A false match would only make an instruction read
/// its operands from memory. The price, on purpose: a table of one, an isolated pointer to a
/// patched operand, is missed (tests_smc.rs patch_table_lone_pointer_is_missed pins this); such
/// an operand needs a store scan above or a run's dump (--smc-sites-file).
fn patch_table_targets(
    code: &[u8],
    code_base: u32,
    instrs: &[(u32, u32)],
    data: &[u8],
    data_base: u32,
    bits: u32,
) -> Vec<(u32, u32, u32)> {
    let code_end = code_base.saturating_add(code.len() as u32);
    let starts: HashSet<u32> = instrs.iter().map(|&(s, _)| s).collect();
    let mut operands: HashMap<u32, u32> = HashMap::new();
    for &(start, end) in instrs {
        let (Some(from), Some(to)) = (start.checked_sub(code_base), end.checked_sub(code_base))
        else {
            continue;
        };
        let Some(b) = code.get(from as usize..to as usize) else {
            continue;
        };
        let mut d =
            iced_x86::Decoder::with_ip(bits, b, start as u64, iced_x86::DecoderOptions::NONE);
        let x = d.decode();
        let co = d.get_constant_offsets(&x);
        if co.has_displacement() && co.displacement_size() == 4 {
            operands.insert(start + co.displacement_offset() as u32, 4);
        }
        if co.has_immediate() && co.immediate_size() == 4 {
            operands.insert(start + co.immediate_offset() as u32, 4);
        }
    }
    operands.retain(|at, _| !starts.contains(at));
    let mut out = Vec::new();
    for (k, w) in data.chunks_exact(4).enumerate() {
        let at = data_base.wrapping_add((k as u32).wrapping_mul(4));
        if (code_base..code_end).contains(&at) {
            continue;
        }
        let Ok(w) = <[u8; 4]>::try_from(w) else {
            continue;
        };
        let v = u32::from_le_bytes(w);
        if let Some(&size) = operands.get(&v) {
            out.push((v, size, at));
        }
    }
    // Entries come in address order: keep those with a matching neighbour word.
    let ats: HashSet<u32> = out.iter().map(|&(_, _, at)| at).collect();
    out.retain(|&(_, _, at)| {
        ats.contains(&at.wrapping_sub(4)) || ats.contains(&at.wrapping_add(4))
    });
    out
}

/// Whether `x` is a direct near or far branch (iced reports its target as an immediate).
fn is_direct_branch(x: &iced_x86::Instruction) -> bool {
    use iced_x86::OpKind as K;
    (0..x.op_count()).any(|n| {
        matches!(
            x.op_kind(n),
            K::NearBranch16 | K::NearBranch32 | K::NearBranch64 | K::FarBranch16 | K::FarBranch32
        )
    })
}

/// Whether a store of `size` bytes at `at` hits the target (displacement or far pointer) of the
/// direct branch that `bytes` (decoded from `ip` in `bits`-bit code) begins with.
fn smc_hits_branch_target(bytes: &[u8], ip: u32, bits: u32, at: u32, size: u32) -> bool {
    let mut d = iced_x86::Decoder::with_ip(bits, bytes, ip as u64, iced_x86::DecoderOptions::NONE);
    let x = d.decode();
    if x.is_invalid() || !is_direct_branch(&x) {
        return false;
    }
    let co = d.get_constant_offsets(&x);
    let mut target = Vec::new();
    if co.has_immediate() {
        target.push(co.immediate_offset()..co.immediate_offset() + co.immediate_size());
    }
    if co.has_immediate2() {
        target.push(co.immediate_offset2()..co.immediate_offset2() + co.immediate_size2());
    }
    (at..at.saturating_add(size)).any(|a| {
        a.checked_sub(ip)
            .is_some_and(|o| target.iter().any(|r| r.contains(&(o as usize))))
    })
}

/// Whether codegen reads instruction `x`'s immediate from guest memory when it is patched
/// (get_op or patched_imm through smc_offsets/smc_offsets16), so a store into it needs no
/// check; `real_mode` for real-mode code (block mode). Not:
/// - a branch's target: iced reports near and far branch displacements as immediates, but
///   codegen bakes the target (control_flow.rs jmp_target, func.rs near_target; issue 1765);
/// - an immediate a generator bakes (issue 1766): ret's count outside real mode (function
///   mode's stack analyses use it), MMX/SSE shuffle, compare and shift immediates, and a
///   second immediate (enter's nesting level, a far pointer's selector);
/// - aam's and aad's base (issue 2574).
pub(crate) fn smc_imm_read(x: &iced_x86::Instruction, real_mode: bool) -> bool {
    use iced_x86::{Mnemonic as M, OpKind as K};
    let ops = || (0..x.op_count()).map(|n| (x.op_kind(n), x.op_register(n)));
    if ops().any(|(k, r)| {
        matches!(
            k,
            K::NearBranch16 | K::NearBranch32 | K::NearBranch64 | K::FarBranch16 | K::FarBranch32
        ) || (k == K::Register && (r.is_mm() || r.is_xmm() || r.is_ymm()))
    }) {
        return false;
    }
    // aam's and aad's base: codegen/misc.rs `Aam | Aad` formats instr.immediate8(), and the IR
    // front end (front.rs Aam/Aad arms, the aam 0 divide error, liveness) uses it too.
    if matches!(x.mnemonic(), M::Aam | M::Aad) {
        return false;
    }
    !matches!(x.mnemonic(), M::Ret | M::Retf) || real_mode
}

/// The target of `variant` (at `ip`) when it is `orig`, a direct near jcc or jmp, with another
/// displacement: a variant codegen translates by leaving for its target (func.rs), not in place.
pub fn smc_branch_retarget(orig: &[u8], variant: &[u8], ip: u32, bits: u32) -> Option<u32> {
    let one = |b: &[u8]| {
        let mut d = iced_x86::Decoder::with_ip(bits, b, ip as u64, iced_x86::DecoderOptions::NONE);
        let x = d.decode();
        (!x.is_invalid() && x.len() == b.len()).then_some(x)
    };
    let (o, v) = (one(orig)?, one(variant)?);
    let near = |x: &iced_x86::Instruction| {
        (x.is_jcc_short_or_near() || x.is_jmp_short_or_near())
            && matches!(
                x.op0_kind(),
                iced_x86::OpKind::NearBranch16 | iced_x86::OpKind::NearBranch32
            )
    };
    (o.code() == v.code()
        && near(&o)
        && near(&v)
        && v.near_branch_target() != o.near_branch_target())
    .then(|| v.near_branch_target() as u32)
}

/// The end of the instructions decoded from `bytes` at `ip` when they end at or after `min_end`
/// on one of `bounds` (addresses where original instructions end), None if they don't within
/// `bytes`, or some don't decode or transfer control.
fn smc_align(bytes: &[u8], ip: u32, bits: u32, min_end: u32, bounds: &[u32]) -> Option<u32> {
    let mut d = iced_x86::Decoder::with_ip(bits, bytes, ip as u64, iced_x86::DecoderOptions::NONE);
    while d.can_decode() {
        let x = d.decode();
        // A variant that jumps is never translated in place (codegen smc.rs): no reason to
        // grow the site for it.
        if x.is_invalid() || x.flow_control() != iced_x86::FlowControl::Next {
            return None;
        }
        let end = x.next_ip32();
        if end >= min_end && bounds.contains(&end) {
            return Some(end);
        }
    }
    None
}

/// The rewritten-instruction sites (see SmcSite) of code `bytes` at `base`: instructions
/// (`instrs`, (start, end) sorted) where a store (`hits`, (address, size)) reaches a byte that
/// isn't a displacement or immediate, with a variant for each constant store (`stored`,
/// (address, bytes)) over the site, alone and all together. A variant must end on an
/// instruction boundary of the original code; the site grows (to 32 bytes) until they do.
pub fn smc_sites(
    bytes: &[u8],
    base: u32,
    instrs: &[(u32, u32)],
    hits: &[(u32, u32)],
    stored: &[(u32, Vec<u8>)],
    bits: u32,
) -> Vec<SmcSite> {
    const MAX: u32 = 32;
    let end_of_code = base + bytes.len() as u32;
    // Out-of-range requests (callers check, but never panic on it) give no bytes.
    let orig = |a: u32, b: u32| -> &[u8] {
        let lo = a.saturating_sub(base) as usize;
        let hi = b.min(end_of_code).saturating_sub(base) as usize;
        bytes.get(lo..hi).unwrap_or(&[])
    };
    // Instructions with a rewritten fixed byte.
    let mut spans: Vec<(u32, u32)> = Vec::new();
    for &(at, size) in hits {
        for (start, end) in overlapped(instrs, at, size) {
            if end > end_of_code || start < base {
                continue;
            }
            let fixed = smc_fixed_bytes(orig(start, end), start, bits);
            let hit = (at.max(start)..(at + size).min(end))
                .any(|a| fixed.get((a - start) as usize).copied().unwrap_or(false));
            if hit {
                spans.push((start, end));
            }
        }
    }
    spans.sort();
    spans.dedup();
    // The bytes of `start..start+MAX` with `stores` over them.
    let overlay = |start: u32, stores: &[&(u32, Vec<u8>)]| -> Vec<u8> {
        let mut v = orig(start, start + MAX).to_vec();
        for (at, b) in stores {
            for (k, &byte) in b.iter().enumerate() {
                let a = at + k as u32;
                if a >= start && a < start + v.len() as u32 {
                    v[(a - start) as usize] = byte;
                }
            }
        }
        v
    };
    let touching = |s: u32, e: u32| -> Vec<&(u32, Vec<u8>)> {
        stored
            .iter()
            .filter(|(at, b)| *at < e && at + b.len() as u32 > s)
            .collect()
    };
    let candidates = |s: u32, e: u32| -> Vec<Vec<u8>> {
        let t = touching(s, e);
        let mut c: Vec<Vec<u8>> = t.iter().map(|st| overlay(s, &[*st])).collect();
        if t.len() > 1 {
            c.push(overlay(s, &t));
        }
        c
    };
    // Grow the spans until every variant that can ends on an original boundary; merge overlaps.
    for _ in 0..8 {
        let mut changed = false;
        let mut next: Vec<(u32, u32)> = Vec::new();
        for &(s, e) in &spans {
            let bounds: Vec<u32> = iced_x86::Decoder::with_ip(
                bits,
                orig(s, s + MAX),
                s as u64,
                iced_x86::DecoderOptions::NONE,
            )
            .into_iter()
            .map(|x| x.next_ip32())
            .collect();
            let mut new_e = e;
            for v in candidates(s, e) {
                if let Some(a) = smc_align(&v, s, bits, e, &bounds) {
                    new_e = new_e.max(a);
                }
            }
            changed |= new_e != e;
            match next.last_mut() {
                Some(last) if last.1 > s => {
                    last.1 = last.1.max(new_e);
                    changed = true;
                }
                _ => next.push((s, new_e)),
            }
        }
        spans = next;
        if !changed {
            break;
        }
    }
    let mut sites = Vec::new();
    for (s, e) in spans {
        let original = orig(s, e).to_vec();
        let key = |b: &[u8]| -> Vec<Option<u8>> {
            let fixed = smc_fixed_bytes(b, s, bits);
            b.iter().zip(fixed).map(|(&x, f)| f.then_some(x)).collect()
        };
        let mut keys = vec![key(&original)];
        let mut variants = vec![original.clone()];
        for v in candidates(s, e) {
            let bounds = [e];
            let Some(head) = v.get(..(e - s) as usize) else {
                continue;
            };
            if smc_align(&v, s, bits, e, &bounds) != Some(e)
                && smc_branch_retarget(&original, head, s, bits).is_none()
            {
                continue;
            }
            let v = head.to_vec();
            let k = key(&v);
            if !keys.contains(&k) {
                keys.push(k);
                variants.push(v);
            }
        }
        sites.push(SmcSite {
            start: s,
            end: e,
            variants,
        });
    }
    sites
}

/// The operand value Looking Glass's texture mappers (System Shock's, the Dark Engine's) hold
/// until their setup code patches in the real one.
const PATCH_PLACEHOLDER: u32 = 0xdead_beef;

/// Whether `x` has an immediate or displacement that is the patch placeholder: its code is
/// written at run time, often through a register tc can't follow (System Shock's mappers patch
/// their texture base, mask and steps through computed addresses), so codegen must read those
/// operands from memory. A false match only costs the memory read.
fn placeholder_operand(x: &iced_x86::Instruction) -> bool {
    use iced_x86::OpKind;
    let imm = (0..x.op_count()).any(|i| {
        matches!(
            x.op_kind(i),
            OpKind::Immediate32 | OpKind::Immediate32to64 | OpKind::Immediate8to32
        ) && x.immediate(i) as u32 == PATCH_PLACEHOLDER
    });
    let disp = (0..x.op_count()).any(|i| x.op_kind(i) == OpKind::Memory)
        && x.memory_displ_size() == 4
        && x.memory_displacement32() == PATCH_PLACEHOLDER;
    imm || disp || shift_placeholder(x)
}

/// A shift or rotate by an immediate count of 20h or more: the processor masks the count to 5
/// bits (Intel SDM vol. 2B, SAL/SAR/SHL/SHR and RCL/RCR/ROL/ROR: "the count is masked to 5
/// bits"; SHLD/SHRD: "the count operand is masked to 5 bits"), so no assembler emits one for a
/// real count. Code that writes its shift counts at run time holds such a placeholder there
/// (System Shock's mappers: 20h; Build's: 0FFh), so the count is read from memory.
pub(crate) fn shift_placeholder(x: &iced_x86::Instruction) -> bool {
    use iced_x86::{Mnemonic::*, OpKind};
    matches!(
        x.mnemonic(),
        Shl | Sal | Shr | Sar | Rol | Ror | Rcl | Rcr | Shld | Shrd
    ) && (0..x.op_count()).any(|i| x.op_kind(i) == OpKind::Immediate8 && x.immediate(i) >= 0x20)
}

#[cfg(test)]
mod tests_smc_placeholders {
    use super::placeholder_operand;

    fn decode(bytes: &[u8]) -> iced_x86::Instruction {
        iced_x86::Decoder::with_ip(32, bytes, 0x499910, iced_x86::DecoderOptions::NONE).decode()
    }

    /// System Shock's mapper loop at 499910 (issue 1517): its placeholder immediates and
    /// displacements are patched; ordinary operands are not.
    #[test]
    fn deadbeef_operands_are_patched() {
        // and ecx,0DEADBEEFh
        assert!(placeholder_operand(&decode(&[
            0x81, 0xe1, 0xef, 0xbe, 0xad, 0xde
        ])));
        // mov al,[ecx-21524111h]
        assert!(placeholder_operand(&decode(&[
            0x8a, 0x81, 0xef, 0xbe, 0xad, 0xde
        ])));
        // mov [ebx-21524111h],al
        assert!(placeholder_operand(&decode(&[
            0x88, 0x83, 0xef, 0xbe, 0xad, 0xde
        ])));
        // add esi,0DEADBEEFh
        assert!(placeholder_operand(&decode(&[
            0x81, 0xc6, 0xef, 0xbe, 0xad, 0xde
        ])));
        // add eax,12345678h; mov al,[ecx+10h]; mov eax,eax
        assert!(!placeholder_operand(&decode(&[
            0x05, 0x78, 0x56, 0x34, 0x12
        ])));
        assert!(!placeholder_operand(&decode(&[0x8a, 0x41, 0x10])));
        assert!(!placeholder_operand(&decode(&[0x8b, 0xc0])));
    }
}

#[cfg(test)]
mod tests {
    use super::overlapped;

    /// With overlapping decodes (sorted by start, ends out of order), every instruction a
    /// store overlaps is found, not only those after the first that ends after it.
    #[test]
    fn smc_store_hits_overlapping_decodes() {
        // 0x100..0x106 (a long instruction), 0x101..0x103 (a decode at another offset, ending
        // before the store), 0x103..0x105, 0x106..0x10a.
        let instrs = [
            (0x100, 0x106),
            (0x101, 0x103),
            (0x103, 0x105),
            (0x106, 0x10a),
        ];
        assert_eq!(
            overlapped(&instrs, 0x104, 1),
            vec![(0x100, 0x106), (0x103, 0x105)]
        );
        assert_eq!(
            overlapped(&instrs, 0x105, 4),
            vec![(0x100, 0x106), (0x106, 0x10a)]
        );
        assert_eq!(overlapped(&instrs, 0x10a, 4), vec![]);
        assert_eq!(overlapped(&instrs, 0x0fc, 4), vec![]);
        assert_eq!(overlapped(&instrs, 0x0fd, 4), vec![(0x100, 0x106)]);
        // A long decode earlier than short ones that end before the store: a binary search on
        // `end <= at` skipped past it (and past 0x105..0x10a).
        let instrs = [
            (0x100, 0x103),
            (0x101, 0x108),
            (0x103, 0x105),
            (0x105, 0x10a),
        ];
        assert_eq!(
            overlapped(&instrs, 0x106, 1),
            vec![(0x101, 0x108), (0x105, 0x10a)]
        );
    }

    /// `Module::check_mode` (H531): 16-bit real-mode modules refuse `--functions` and accept
    /// real-mode IR (`functions = false`), while 32-bit Windows, flat DOS, and 64-bit Windows
    /// accept both.
    #[test]
    fn module_check_mode_rules() {
        use crate::{Block, BlockType, DOSModule, Instr, Module, State, WindowsModule};

        let real = Module::DOS(DOSModule {
            load_segment: 0x823,
            stack_segment: 0x823,
            stack_pointer: 0xfffe,
            code_memory: 0x8230..0x8236,
            ..Default::default()
        });
        let err = real
            .check_mode(true)
            .expect_err("real-mode DOS must refuse --functions");
        assert!(err.to_string().contains("--functions"), "{err}");
        real.check_mode(false).unwrap();

        let win32 = Module::Windows(WindowsModule {
            bits: 32,
            ..Default::default()
        });
        win32.check_mode(true).unwrap();
        win32.check_mode(false).unwrap();

        let flat_dos = Module::Windows(WindowsModule {
            bits: 32,
            flat_dos: true,
            ..Default::default()
        });
        flat_dos.check_mode(true).unwrap();
        flat_dos.check_mode(false).unwrap();

        let win64 = Module::Windows(WindowsModule {
            bits: 64,
            ..Default::default()
        });
        win64.check_mode(true).unwrap();
        win64.check_mode(false).unwrap();

        // Also verify `State::generate` enforces `check_mode` for real-mode `--functions`.
        let mut state = State {
            module: real,
            ..Default::default()
        };
        let code = [0xc3u8]; // ret
        let instrs = iced_x86::Decoder::with_ip(16, &code, 0, iced_x86::DecoderOptions::NONE)
            .into_iter()
            .map(|iced| Instr {
                ip: state.module.local_addr(iced.ip32()),
                iced,
                hint: None,
            })
            .collect();
        state.blocks.insert(
            0x8230,
            Block {
                name: None,
                ty: BlockType::Instrs(instrs),
            },
        );
        let dir = std::env::temp_dir().join(format!("tc-check-mode-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let gen_err = state
            .generate(false, true, false, dir.to_str().unwrap())
            .expect_err("State::generate must refuse --functions on real-mode DOS");
        assert!(gen_err.to_string().contains("--functions"), "{gen_err}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
