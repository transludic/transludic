//! The DOS "API surface": a stable name for each service a DOS program can ask of the emulated
//! machine (an interrupt function, an I/O port, a memory-mapped region), as the dispatchers of
//! this crate tell them apart. The pre-translation test gate (deusex-web tools/api_coverage.py)
//! counts each as a required function of a game: tc --report-dos-services lists them from the
//! program's code, and THESEUS_DOS_SERVICES=<file> lists those a run used (for narrowing only).
//!
//! Names (hex digits upper case):
//! - `int21:3D`: vectors dispatched on AH (10h, 16h, 1Ah, 21h); a function dispatched again on
//!   AL is `int21:44.00`, `int10:10.12`, `int10:4F.01`;
//! - `int31:0501`: vectors dispatched on AX (31h DPMI, 33h mouse, 2Fh multiplex, 15h);
//! - `int11`: a vector with no functions (11h, 12h, 03h, and any other);
//! - `port:0x3DA/in`, `port:0x3C9/out`; the Sound Blaster's ports, at the base BLASTER names,
//!   as `port:0x220+0xC/out`;
//! - `mem:A0000` (the VGA window), `mem:B8000` (colour text), `mem:B0000` (mono), `mem:bda+0x6C`
//!   (a BIOS data area field at 0040:006C).
//!
//! A static listing that can't tell the function uses `int21:*` (every function this crate
//! dispatches for the vector), and `port:*/out` for a port it can't tell.

use std::collections::BTreeMap;
use std::sync::Mutex;

/// The Sound Blaster's base port (BLASTER=A220).
pub const SB_BASE: u16 = 0x220;

/// How a vector picks its function.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Selector {
    /// AH.
    Ah,
    /// AX.
    Ax,
    /// None: the vector is one service.
    None,
}

pub fn selector(vector: u8) -> Selector {
    match vector {
        0x10 | 0x16 | 0x1a | 0x21 => Selector::Ah,
        0x31 | 0x33 | 0x2f | 0x15 => Selector::Ax,
        _ => Selector::None,
    }
}

/// AH functions that dispatch again on AL.
pub fn has_subfunction(vector: u8, ah: u8) -> bool {
    matches!((vector, ah), (0x21, 0x44) | (0x10, 0x10) | (0x10, 0x4f))
}

/// The name of `int vector` with `ax`.
pub fn int_name(vector: u8, ax: u16) -> String {
    let (ah, al) = ((ax >> 8) as u8, ax as u8);
    match selector(vector) {
        Selector::Ah if has_subfunction(vector, ah) => format!("int{vector:02X}:{ah:02X}.{al:02X}"),
        Selector::Ah => format!("int{vector:02X}:{ah:02X}"),
        Selector::Ax => format!("int{vector:02X}:{ax:04X}"),
        Selector::None => format!("int{vector:02X}"),
    }
}

/// The name of an access to I/O port `port` (`out`: a write).
pub fn port_name(port: u16, out: bool) -> String {
    let dir = if out { "out" } else { "in" };
    if (SB_BASE..SB_BASE + 0x10).contains(&port) {
        format!("port:{SB_BASE:#X}+{:#X}/{dir}", port - SB_BASE).replace("0X", "0x")
    } else {
        format!("port:{port:#X}/{dir}").replace("0X", "0x")
    }
}

/// The name of the memory-mapped region a linear address is in, if it is one.
pub fn mem_name(addr: u32) -> Option<String> {
    Some(match addr {
        0x400..=0x4ff => format!("mem:bda+{:#X}", addr - 0x400).replace("0X", "0x"),
        0xa0000..=0xaffff => "mem:A0000".into(),
        0xb0000..=0xb7fff => "mem:B0000".into(),
        0xb8000..=0xbffff => "mem:B8000".into(),
        _ => return None,
    })
}

/// THESEUS_DOS_SERVICES=<file>: the services a run used, with counts, one per line
/// ("<count> <name>"). The file is rewritten when a service is first used and at exit, so a run
/// that is killed still leaves the set.
struct Used {
    path: Option<String>,
    counts: BTreeMap<String, u64>,
}

static USED: Mutex<Option<Used>> = Mutex::new(None);

fn enabled_path() -> Option<String> {
    #[cfg(not(target_family = "wasm"))]
    {
        std::env::var("THESEUS_DOS_SERVICES")
            .ok()
            .filter(|p| !p.is_empty())
    }
    #[cfg(target_family = "wasm")]
    {
        None
    }
}

/// Whether the counter is on (cheap after the first call).
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| enabled_path().is_some())
}

/// Count a use of the service `name` (call only when `on()`).
pub fn note(name: impl FnOnce() -> String) {
    let mut g = USED.lock().unwrap_or_else(|e| e.into_inner());
    let used = g.get_or_insert_with(|| Used {
        path: enabled_path(),
        counts: BTreeMap::new(),
    });
    let name = name();
    let n = used.counts.entry(name).or_insert(0);
    *n += 1;
    if *n == 1 {
        write(used);
    }
}

pub fn note_int(vector: u8, ax: u16) {
    if on() {
        note(|| int_name(vector, ax));
    }
}

pub fn note_port(port: u16, out: bool) {
    if on() {
        note(|| port_name(port, out));
    }
}

/// Write the counts now (at exit).
pub fn flush() {
    if !on() {
        return;
    }
    if let Some(used) = USED.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        write(used);
    }
}

fn write(used: &Used) {
    let Some(path) = &used.path else { return };
    let mut s = String::new();
    for (name, n) in &used.counts {
        s.push_str(&format!("{n} {name}\n"));
    }
    if let Err(e) = std::fs::write(path, s) {
        log::warn!("THESEUS_DOS_SERVICES: {path}: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(int_name(0x21, 0x3d02), "int21:3D");
        assert_eq!(int_name(0x21, 0x4400), "int21:44.00");
        assert_eq!(int_name(0x10, 0x1012), "int10:10.12");
        assert_eq!(int_name(0x10, 0x4f01), "int10:4F.01");
        assert_eq!(int_name(0x10, 0x0013), "int10:00");
        assert_eq!(int_name(0x31, 0x0501), "int31:0501");
        assert_eq!(int_name(0x33, 0x0003), "int33:0003");
        assert_eq!(int_name(0x2f, 0x1687), "int2F:1687");
        assert_eq!(int_name(0x11, 0x1234), "int11");
        assert_eq!(port_name(0x22c, true), "port:0x220+0xC/out");
        assert_eq!(port_name(0x220, false), "port:0x220+0x0/in");
        assert_eq!(port_name(0x3da, false), "port:0x3DA/in");
        assert_eq!(port_name(0x40, true), "port:0x40/out");
        assert_eq!(mem_name(0x46c).as_deref(), Some("mem:bda+0x6C"));
        assert_eq!(mem_name(0xa0000).as_deref(), Some("mem:A0000"));
        assert_eq!(mem_name(0xb8010).as_deref(), Some("mem:B8000"));
        assert_eq!(mem_name(0x10000), None);
    }
}
