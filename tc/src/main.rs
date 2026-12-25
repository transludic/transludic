use anyhow::anyhow;
use tc::{AddrInfo, IP, Module};

fn parse_hex(val: &str) -> Result<u32, String> {
    u32::from_str_radix(val, 16).map_err(|err| err.to_string())
}

fn parse_ip(val: &str) -> Result<IP, String> {
    if let Some((seg, ofs)) = val.split_once(':') {
        let seg = u16::from_str_radix(seg, 16).map_err(|err| err.to_string())?;
        let ofs = u16::from_str_radix(ofs, 16).map_err(|err| err.to_string())?;
        Ok(IP::Seg((seg, ofs).into()))
    } else {
        let addr = u32::from_str_radix(val, 16).map_err(|err| err.to_string())?;
        Ok(IP::Flat(addr))
    }
}

fn parse_ip_range(val: &str) -> Result<std::ops::Range<IP>, String> {
    let (start, end) = val
        .split_once("..")
        .ok_or_else(|| "range must include '..'".to_string())?;
    let start = parse_ip(start)?;
    let end = parse_ip(end)?;
    Ok(start..end)
}

fn parse_extern(val: &str) -> Result<(IP, Option<String>), String> {
    let (val, name) = match val.split_once('=') {
        None => (val, None),
        Some((val, name)) => (val, Some(name.into())),
    };
    Ok((parse_ip(val)?, name))
}

#[derive(argh::FromArgs)]
/// theseus compiler
struct Args {
    /// scan data sections for code-looking pointers
    #[argh(switch)]
    scan_memory: bool,

    /// scan immediates for code-looking pointers
    #[argh(switch)]
    scan_immediates: bool,

    /// scan unexplored code ranges for function prologues
    #[argh(switch)]
    scan_prologues: bool,

    /// additional addresses to create a block
    #[argh(option, from_str_fn(parse_ip))]
    entry_point: Vec<IP>,

    /// file with additional entry point addresses, one hex address per line
    #[argh(option)]
    entry_points_file: Option<String>,

    /// make the --entry-points-file addresses function entries even where a block falls or
    /// jumps into them (targets of jump tables the translator doesn't resolve)
    #[argh(switch)]
    force_entries: bool,

    /// instruction bytes a run of the program wrote into its code (one "<hex address> <hex
    /// bytes>" per line; a memory-dump diff): rewrites whose writer tc can't follow, translated
    /// as variants like the program's constant stores (issue 1591)
    #[argh(option)]
    smc_sites_file: Option<String>,

    /// additional addresses containing pointers to code
    #[argh(option, from_str_fn(parse_ip_range))]
    jump_table: Vec<std::ops::Range<IP>>,

    /// additional address ranges to scan for code
    #[argh(option, from_str_fn(parse_ip_range))]
    entry_points: Vec<std::ops::Range<IP>>,

    /// ghidra symbols csv
    #[argh(option)]
    symbols_csv: Option<String>,

    /// path to input executable
    #[argh(option)]
    exe: String,

    /// code a DOS program loads at run time, as seg:path (repeatable): an MZ image, or raw
    /// code (a Sierra SCI .DRV) placed at seg:0
    #[argh(option)]
    load: Vec<String>,

    /// path to output directory
    #[argh(option)]
    out: String,

    /// blocks written by hand
    #[argh(option, long = "extern", from_str_fn(parse_extern))]
    externs: Vec<(IP, Option<String>)>,

    /// emit output that traces each basic block as it's executed
    #[argh(switch)]
    trace: bool,
    /// translate whole functions (registers in locals, native calls) instead of single blocks
    #[argh(switch)]
    functions: bool,
    /// with --functions: assume callees preserve ebx/esi/edi/ebp and take no arguments in
    /// them, so only eax/ecx/edx/esp cross calls (unsafe for hand-written asm conventions)
    #[argh(switch)]
    abi_trust: bool,
    /// route every import to a generated stub that panics (for translating a module whose
    /// imports winapi doesn't provide, e.g. to check that its code translates and compiles)
    #[argh(switch)]
    stub_imports: bool,
    /// multi-module program layout (see tc/src/layout.rs); --exe must be one of its modules,
    /// which is then translated at its layout base with imports from the others resolved
    #[argh(option)]
    layout: Option<String>,
    /// write the generated Rust as emitted, without running rustfmt over it (rustfmt is most
    /// of tc's time on large programs)
    #[argh(switch)]
    no_rustfmt: bool,

    /// write <out>/indirect.txt: the indirect calls and jumps whose targets stay unresolved
    #[argh(switch)]
    report_indirect: bool,
    /// file listing the builtins winapi provides ("dll::func" per line); other system imports
    /// become generated stubs that panic when called
    #[argh(option)]
    builtins: Option<String>,
    /// translate SSE/SSE2/SSE3 in 32-bit code (and report SSE2 and CMOV in cpuid); the program
    /// then needs the runtime's x64 feature, for the xmm registers
    #[argh(switch)]
    sse: bool,
    /// what the output is compiled for: native (functions lowered to IR, TC_IR, aren't split at
    /// any size) or wasm. Without it the output does for both
    #[argh(option)]
    target: Option<tc::Target>,
    /// with --layout and --builtins: write the program crate's builtin table to this file
    /// and exit (--exe is ignored)
    #[argh(option)]
    emit_builtins: Option<String>,
    /// treat winapi's stub builtins (todo!/unimplemented!/panic! bodies, dllexport(stub),
    /// unimplemented_call!) as missing: panicking stubs that name the import, not found by
    /// GetProcAddress (also TC_STRICT_STUBS=1)
    #[argh(switch)]
    strict_stubs: bool,
    /// flat DOS: emit Mode X (vga_planar) cold-path window checks in IR mode so the crate builds
    /// against runtime's vga_planar feature (also TC_VGA_PLANAR=1)
    #[argh(switch)]
    vga_planar: bool,
    /// turn any IR-refused function into a translation error instead of falling back to the
    /// interpreter (also TC_IR_STRICT=1)
    #[argh(switch)]
    strict_ir: bool,
    /// with --layout: write a report of the program's unimplemented and stub imports and
    /// whether its code reaches them (<layout stem>.txt and .json) to this directory and exit
    /// (--exe is ignored; see tc/src/stubreport.rs)
    #[argh(option)]
    report_imports: Option<String>,
    /// a DOS program: after discovery, write the DOS services its code uses (int functions,
    /// ports, memory-mapped regions; see tc/src/dosreport.rs) to this JSON file and exit
    #[argh(option)]
    report_dos_services: Option<String>,
    /// with --report-imports: a run's call profile (THESEUS_CALL_PROFILE) to mark what ran
    #[argh(option)]
    import_profile: Option<String>,
}

fn run() -> anyhow::Result<()> {
    logger::init();
    let args: Args = argh::from_env();

    let mut state = tc::State::default();

    state.vga_planar =
        args.vga_planar || std::env::var("TC_VGA_PLANAR").is_ok_and(|v| !v.is_empty() && v != "0");
    state.strict_ir =
        args.strict_ir || std::env::var("TC_IR_STRICT").is_ok_and(|v| !v.is_empty() && v != "0");
    if let Some(path) = &args.symbols_csv {
        state.load_symbols(std::fs::File::open(path)?)?;
    }
    for (addr, name) in args.externs {
        let name = name.unwrap_or_else(|| format!("x{}", addr));
        state.addr_info.insert(
            addr.to_addr(),
            AddrInfo {
                name: format!("crate::externs::{}", name),
                is_extern: true,
            },
        );
    }

    if let Some(out) = &args.emit_builtins {
        let (Some(layout), Some(have)) = (&args.layout, &args.builtins) else {
            anyhow::bail!("--emit-builtins needs --layout and --builtins");
        };
        let mut layout = tc::layout::Layout::load(layout)?;
        let mut have: std::collections::HashSet<String> = std::fs::read_to_string(have)?
            .lines()
            .map(|l| l.trim().to_string())
            .collect();
        if tc::stubreport::strict_stubs(args.strict_stubs) {
            tc::stubreport::remove_stubs(&mut have);
            tc::stubreport::remove_layer_stubs(&mut layout.layer);
        }
        std::fs::write(out, layout.emit_builtins(&have))?;
        return Ok(());
    }
    if let Some(out) = &args.report_imports {
        let Some(layout) = &args.layout else {
            anyhow::bail!("--report-imports needs --layout");
        };
        let have = match &args.builtins {
            Some(path) => Some(
                std::fs::read_to_string(path)?
                    .lines()
                    .map(|l| l.trim().to_string())
                    .collect(),
            ),
            None => None,
        };
        return tc::stubreport::run(
            layout,
            tc::stubreport::Options {
                scan_immediates: args.scan_immediates,
                scan_memory: args.scan_memory,
                scan_prologues: args.scan_prologues,
                have,
                profile: args.import_profile.clone(),
                out: out.clone(),
            },
        );
    }
    let buf = std::fs::read(&args.exe).unwrap();
    if args.exe.to_ascii_lowercase().ends_with(".com") {
        state.module = Module::DOS(tc::com::load_com(&mut state.mem, buf));
    } else if args.exe.to_ascii_lowercase().ends_with(".exe")
        || args.exe.to_ascii_lowercase().ends_with(".dll")
        || is_pe(&buf)
    {
        let mut base = None;
        if let Some(path) = &args.layout {
            let layout = tc::layout::Layout::load(path)?;
            let me = std::fs::canonicalize(&args.exe)?;
            let index = layout
                .modules
                .iter()
                .position(|m| std::fs::canonicalize(&m.file).ok().as_ref() == Some(&me))
                .ok_or_else(|| anyhow!("{} is not in the layout {path}", args.exe))?;
            base = Some(layout.modules[index].base);
            log::info!(
                "layout: {} at {:#x}",
                layout.modules[index].stem,
                layout.modules[index].base
            );
            state.layout = Some((layout, index));
        }
        state.module = tc::exe::load_exe_at(&mut state.mem, buf, None, base)?;
        state.apply_layout()?;
        let mut have: Option<std::collections::HashSet<String>> =
            match (&args.builtins, &args.layout) {
                (Some(path), None) if !args.stub_imports => Some(
                    std::fs::read_to_string(path)?
                        .lines()
                        .map(|l| l.trim().to_string())
                        .collect(),
                ),
                _ => None,
            };
        if let Some(have) = &mut have
            && tc::stubreport::strict_stubs(args.strict_stubs)
        {
            tc::stubreport::remove_stubs(have);
        }
        let stub = if args.stub_imports {
            Some(None)
        } else {
            have.as_ref().map(Some)
        };
        state.init_imports(stub);
    } else {
        anyhow::bail!("unexpected file extension");
    }
    for load in &args.load {
        let Some((seg, path)) = load.split_once(':') else {
            anyhow::bail!("--load: should be of the form 'seg:path'");
        };
        let seg = parse_hex(seg)
            .ok()
            .and_then(|s| u16::try_from(s).ok())
            .ok_or_else(|| anyhow!("--load: bad segment"))?;
        let buf = std::fs::read(path)?;
        let at = tc::exe::load_runtime_part(&mut state.mem, buf, seg)?;
        log::info!(
            "--load {path} at {seg:04x}:0000 ({:#x}..{:#x})",
            at.start,
            at.end
        );
    }

    state.init_system_hooks();

    let mut entry_points = vec![];
    for ip in args.entry_point {
        if matches!(ip, IP::Seg(_)) != state.module.segment_addressed() {
            anyhow::bail!("--entry-point {ip} must be ip");
        }
        entry_points.push(tc::EntryPoint::Single(ip));
    }
    if let Some(path) = &args.entry_points_file {
        let mut forced = Vec::new();
        for line in std::fs::read_to_string(path)?.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let ip = parse_ip(line)
                .map_err(|err| anyhow::anyhow!("{path}: bad address {line:?}: {err}"))?;
            entry_points.push(tc::EntryPoint::Single(ip));
            forced.push(ip.to_addr());
        }
        if args.force_entries {
            tc::set_forced_entries(forced);
        }
    }
    for range in args.jump_table {
        let mut src = range.start; // TODO
        while src <= range.end {
            let next: IP;
            let dst = if state.module.segment_addressed() {
                let IP::Seg(addr) = src else {
                    anyhow::bail!("--jump-table {src} must be seg:ofs");
                };
                next = IP::Seg((addr.seg, addr.ofs + 2).into());
                let val = state.mem.read::<u16>(src.to_addr());
                IP::Seg((addr.seg, val).into())
            } else {
                let IP::Flat(addr) = src else {
                    anyhow::bail!("--jump-table {src} must be flat address");
                };
                if addr == 0 {
                    continue;
                }
                next = IP::Flat(addr + 4);
                let val = state.mem.read::<u32>(src.to_addr());
                IP::Flat(val)
            };
            log::info!("jump table {src} -> {dst}");
            entry_points.push(tc::EntryPoint::Single(dst));
            src = next;
        }
    }
    for range in args.entry_points {
        if matches!(range.start, IP::Seg(_)) != state.module.segment_addressed() {
            anyhow::bail!("--entry-points {ip} must be ip", ip = range.start);
        }
        if matches!(range.end, IP::Seg(_)) != state.module.segment_addressed() {
            anyhow::bail!("--entry-points {ip} must be ip", ip = range.end);
        }
        entry_points.push(tc::EntryPoint::Range(range));
    }

    let mut candidates = Vec::new();
    // Before discovery: a mode the module's code can't be translated in fails now, not after it.
    state.module.check_mode(args.functions)?;
    if let Module::Windows(m) = &state.module {
        entry_points.extend(
            m.exports
                .iter()
                .map(|&a| tc::EntryPoint::Single(IP::Flat(a))),
        );
        entry_points.extend(
            m.reloc_entries
                .iter()
                .map(|&a| tc::EntryPoint::Single(IP::Flat(a))),
        );
        // x64: every function the exception directory lists.
        entry_points.extend(
            m.func_starts
                .iter()
                .map(|&a| tc::EntryPoint::Single(IP::Flat(a))),
        );
        candidates = m.reloc_pointers.clone();
        log::info!(
            "{} exports, {} code pointers in data, {} in code",
            m.exports.len(),
            m.reloc_entries.len(),
            candidates.len()
        );
        if !m.pointer_tables.is_empty() {
            log::info!(
                "{} tables of relocated pointers in the code, {} pointers: no scan hit inside \
                 one is code",
                m.pointer_tables.len(),
                m.pointer_tables
                    .iter()
                    .map(|r| (r.end - r.start) / 4)
                    .sum::<u32>()
            );
        }
    }

    // Before discovery, which splits blocks after the instructions IR mode steps: without --sse
    // the SSE ones are among them.
    tc::SSE32.store(args.sse, std::sync::atomic::Ordering::Relaxed);
    if args.functions {
        state.ir_steps = tc::Steps::from_env();
    }
    state.gather(tc::Gather {
        scan_immediates: args.scan_immediates,
        scan_memory: args.scan_memory,
        scan_prologues: args.scan_prologues,
        entry_points: entry_points.clone(),
        candidates: candidates.clone(),
    });

    if let Some(out) = &args.report_dos_services {
        return tc::dosreport::run(&state, out, &args.exe);
    }
    tc::RUSTFMT.store(!args.no_rustfmt, std::sync::atomic::Ordering::Relaxed);
    tc::REPORT_INDIRECT.store(args.report_indirect, std::sync::atomic::Ordering::Relaxed);
    if let Some(t) = args.target {
        tc::TARGET.set(t).unwrap();
    }
    if args.trace && !matches!(state.module, Module::DOS(_)) {
        // The traces are DOSBox-format state dumps (Context::dump_dosbox).
        anyhow::bail!("--trace is only supported for DOS modules");
    }
    if let Some(path) = &args.smc_sites_file {
        state.smc_observed = parse_smc_sites(&std::fs::read_to_string(path)?)
            .map_err(|err| anyhow::anyhow!("{path}: {err}"))?;
    }
    // Code only a patched branch reaches (Thief II's span loop retargets a jg to code no
    // other path jumps to): gather again with those targets, so the branch's variant leaves
    // for translated code there. Function mode only (block mode interprets the variant), and
    // as weak candidates: a target from a byte-scan false positive is validated like any
    // other code pointer, and never becomes a (forced) entry point.
    let missing = if args.functions {
        state.smc_missing_targets()
    } else {
        Vec::new()
    };
    if !missing.is_empty() {
        log::info!(
            "smc: gathering again from {} patched branch targets: {missing:x?}",
            missing.len()
        );
        let mut candidates = candidates;
        candidates.extend(missing.iter().copied());
        state.gather(tc::Gather {
            scan_immediates: args.scan_immediates,
            scan_memory: args.scan_memory,
            scan_prologues: args.scan_prologues,
            entry_points,
            candidates,
        });
    }
    state.generate(args.trace, args.functions, args.abi_trust, &args.out)
}

/// Whether `buf` is a PE image (MZ header pointing at a "PE\0\0" signature), whatever its
/// file's extension: a DLL a program loads under another name (StarCraft's Storm loads its
/// network providers, *.snp).
fn is_pe(buf: &[u8]) -> bool {
    if buf.len() < 0x40 || &buf[..2] != b"MZ" {
        return false;
    }
    let pe = u32::from_le_bytes(buf[0x3c..0x40].try_into().unwrap()) as usize;
    buf.get(pe..pe + 4) == Some(b"PE\0\0")
}

fn main() {
    if let Err(err) = run() {
        log::error!("error: {err}");
        std::process::exit(1);
    }
}

/// tc --smc-sites-file: "<hex address> <hex bytes>" lines, `#` comments.
fn parse_smc_sites(text: &str) -> Result<Vec<(u32, Vec<u8>)>, String> {
    let mut sites = Vec::new();
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let (addr, hex) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| format!("bad line {line:?}"))?;
        let addr = u32::from_str_radix(addr, 16).map_err(|e| format!("{line:?}: {e}"))?;
        let hex = hex.trim();
        if hex.is_empty() || hex.len() % 2 != 0 {
            return Err(format!("{line:?}: odd hex bytes"));
        }
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(hex.get(i..i + 2).unwrap_or(""), 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|e| format!("{line:?}: {e}"))?;
        sites.push((addr, bytes));
    }
    Ok(sites)
}
