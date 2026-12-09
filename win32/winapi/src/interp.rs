//! The runtime's interpreter fallback (runtime interp.rs, feature `interp`, on through winapi's
//! default feature of the same name): what code it may run, its configuration, its reports.
//!
//! - **Where:** the executable sections of the program's modules (from their PE headers in guest
//!   memory), and allocations made executable (VirtualAlloc/VirtualProtect with PAGE_EXECUTE*).
//!   THESEUS_INTERP_HEAP=1: anywhere (code generated into ordinary heap memory).
//! - **Reports:** each address first interpreted, once, through `host::report("interp")`:
//!   natively a `THESEUS_INTERP {"kind":"interp-entry","addr":..,"region":..}` line on stderr,
//!   on the web the page's console and telemetry (web/testrun.ts). Regions: "image" (code tc
//!   missed: feed it to tc's --entry-points-file; natively also THESEUS_MISSING_ADDRS=<file>),
//!   "heap" (made at run time), "forced" (THESEUS_INTERP_FORCE), "cold" (THESEUS_COLD).
//! - THESEUS_INTERP=0: off (dispatch panics on untranslated code, as without the feature).
//!   THESEUS_INTERP_LOG=1: every entry and exit on stderr.
//! - THESEUS_INTERP_FORCE=<list>: drop translated functions from the code map so that dispatch
//!   reaching them interprets them (testing the interpreter on the program's own code; direct
//!   calls still run the translation). Comma-separated: a function's entry (hex; all of its
//!   blocks), `<lo>-<hi>` (hex; the blocks in that range), `auto:<per mille>[:<seed>]` (that
//!   share of all functions, picked by a hash). THESEUS_INTERP_DIFF (hookbench.rs) compares
//!   such functions interpreted against their translation.

use runtime::{Memory, ModuleData};

/// Read the configuration from the environment (the page's on the web).
pub fn configure() {
    use runtime::interp_api::*;
    let var = |k: &str| host::env_var(k);
    if var("THESEUS_INTERP").as_deref() == Some("0") {
        set_enabled(false);
    }
    if var("THESEUS_INTERP_LOG").is_some_and(|v| v != "0") {
        set_log(true);
    }
    if var("THESEUS_INTERP_HEAP").as_deref() == Some("1") {
        set_heap_code(true);
    }
    if let Some(list) = var("THESEUS_INTERP_FORCE") {
        let (mut entries, mut ranges, mut auto) = (Vec::new(), Vec::new(), None);
        let hex = |s: &str| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
        for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(a) = item.strip_prefix("auto:") {
                let mut it = a.split(':');
                let per_mille = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                let seed = it.next().and_then(|v| v.parse().ok()).unwrap_or(0);
                auto = Some((seed, per_mille));
            } else if let Some((lo, hi)) = item.split_once('-') {
                match (hex(lo), hex(hi)) {
                    (Some(lo), Some(hi)) => ranges.push((lo, hi)),
                    _ => log::warn!("THESEUS_INTERP_FORCE: bad range {item:?}"),
                }
            } else {
                match hex(item) {
                    Some(a) => entries.push(a),
                    None => log::warn!("THESEUS_INTERP_FORCE: bad address {item:?}"),
                }
            }
        }
        log::info!("THESEUS_INTERP_FORCE: entries {entries:x?}, ranges {ranges:x?}, auto {auto:?}");
        set_force(entries, ranges, auto);
    }
    configure_cold();
    set_report(report);
}

/// THESEUS_COLD=<file>: the program's cold functions (prune to profile, runtime cold.rs), their
/// entry addresses in hex, one per line (web/wasm_split.py writes it with the cold module). Until
/// the cold module is callable in a thread (cold_ready), the interpreter runs them there.
/// Natively there's none: every cold function stays interpreted, which is how a pruned build's
/// interpreter cost is measured with an ordinary one. Each interpreted entry at a cold address is
/// counted: `cold_report` (every COLD_REPORT_FRAMES presented frames) reports the counts, through
/// `host::report("cold")` (THESEUS_COLD lines natively; the page's console and telemetry) and,
/// natively, as the file THESEUS_COLD_HITS=<file> ("<addr> <count>" lines, most first): the next
/// build's keep list adds them (deusex-web tools/keep_funcs.py).
fn configure_cold() {
    let Some(path) = host::env_var("THESEUS_COLD") else {
        return;
    };
    let text = match host::fs::read(&path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            // Without the list cold code would be entered before its module is there.
            log::error!("THESEUS_COLD: can't read {path}: {e}");
            runtime::note_failure("cold-list", 0);
            return;
        }
    };
    let entries: Vec<u32> = text
        .split_whitespace()
        .filter_map(|w| u32::from_str_radix(w.trim_start_matches("0x"), 16).ok())
        .collect();
    log::info!("THESEUS_COLD: {} cold functions ({path})", entries.len());
    runtime::set_cold(entries, cold_ready);
}

/// Whether the cold code is callable in this thread: its module is instantiated here, or it is
/// fully downloaded and can be now (host code_module_ready; never waits on the network).
fn cold_ready() -> bool {
    static INDEX: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    INDEX
        .get_or_init(|| host::code_module_index("cold"))
        .is_some_and(host::code_module_ready)
}

const COLD_REPORT_FRAMES: u64 = 600;

/// A presented frame (user32 dump_frame, gdi32 SwapBuffers): every COLD_REPORT_FRAMES-th
/// reports the interpreted entries at cold addresses, when there are new ones (configure_cold).
pub(crate) fn cold_report() {
    use std::sync::atomic::{AtomicU64, Ordering};
    static FRAMES: AtomicU64 = AtomicU64::new(0);
    static LAST: AtomicU64 = AtomicU64::new(0);
    let frame = FRAMES.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if frame % COLD_REPORT_FRAMES != 0 || !runtime::cold_active() {
        return;
    }
    let hits = runtime::cold_hits();
    let total: u64 = hits.iter().map(|&(_, n)| n).sum();
    if total == LAST.swap(total, Ordering::Relaxed) {
        return;
    }
    let top: Vec<String> = hits
        .iter()
        .take(20)
        .map(|(a, n)| format!(r#"["{a:#x}",{n}]"#))
        .collect();
    host::report(
        "cold",
        &format!(
            r#"{{"kind":"cold-hits","frame":{frame},"addrs":{},"hits":{total},"top":[{}]}}"#,
            hits.len(),
            top.join(",")
        ),
    );
    #[cfg(not(target_family = "wasm"))]
    if let Ok(path) = std::env::var("THESEUS_COLD_HITS") {
        let lines: String = hits.iter().map(|(a, n)| format!("{a:#x} {n}\n")).collect();
        let _ = std::fs::write(path, lines);
    }
}

fn report(addr: u32, region: &'static str) {
    let json = format!(r#"{{"kind":"interp-entry","addr":"{addr:#x}","region":"{region}"}}"#);
    host::report("interp", &json);
    // The test bots count these as events (bot.rs).
    crate::bot::event(json);
}

/// The executable sections of each module (its PE section headers, which tc maps with the
/// image), or the whole image if it has no headers in memory.
pub fn register_modules(memory: &Memory, modules: &[&'static ModuleData]) {
    for m in modules {
        register_image(memory, m.name, m.base, m.size);
    }
}

/// A program translated as a single exe (winapi::run): its image's size from its header.
pub fn register_exe(memory: &Memory, base: u32) {
    if memory.read::<u16>(base) != 0x5a4d {
        return;
    }
    let pe = base.wrapping_add(memory.read::<u32>(base + 0x3c));
    if memory.read::<u32>(pe) == 0x4550 {
        register_image(memory, "exe", base, memory.read::<u32>(pe + 0x50));
    }
}

fn register_image(memory: &Memory, name: &str, base: u32, size: u32) {
    let ranges = exec_sections(memory, base, size);
    let ranges = if ranges.is_empty() {
        vec![(base, base.wrapping_add(size))]
    } else {
        ranges
    };
    for &(lo, hi) in &ranges {
        log::debug!("interp: {name} code {lo:#x}-{hi:#x}");
        runtime::interp_api::add_code_range(lo, hi, true);
    }
}

fn exec_sections(memory: &Memory, base: u32, size: u32) -> Vec<(u32, u32)> {
    const IMAGE_SCN_CNT_CODE: u32 = 0x20;
    const IMAGE_SCN_MEM_EXECUTE: u32 = 0x2000_0000;
    if size < 0x400 || memory.read::<u16>(base) != 0x5a4d {
        return Vec::new();
    }
    let pe = base.wrapping_add(memory.read::<u32>(base + 0x3c));
    if pe.wrapping_sub(base) >= size || memory.read::<u32>(pe) != 0x4550 {
        return Vec::new();
    }
    let count = memory.read::<u16>(pe + 6) as u32;
    let table = pe + 24 + memory.read::<u16>(pe + 20) as u32;
    (0..count.min(96))
        .filter_map(|k| {
            let s = table + k * 40;
            let (vsize, rva, flags) = (
                memory.read::<u32>(s + 8),
                memory.read::<u32>(s + 12),
                memory.read::<u32>(s + 36),
            );
            (flags & (IMAGE_SCN_CNT_CODE | IMAGE_SCN_MEM_EXECUTE) != 0 && rva < size).then(|| {
                let lo = base + rva;
                (lo, lo + vsize.max(1).min(size - rva))
            })
        })
        .collect()
}

/// Memory given (or changed to) a PAGE_EXECUTE* protection: code made at run time.
pub fn note_protection(addr: u32, size: u32, protect: u32) {
    const EXECUTE_ANY: u32 = 0x10 | 0x20 | 0x40 | 0x80;
    if protect & EXECUTE_ANY != 0 && addr != 0 && size != 0 {
        runtime::interp_api::add_code_range(addr, addr.saturating_add(size), false);
    }
}
