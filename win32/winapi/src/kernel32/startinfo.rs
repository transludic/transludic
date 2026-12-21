// provenance-file: wine-informed dlls/kernelbase/process.c; dlls/kernel32/kernel_main.c; dlls/ntdll/unix/env.c; server/process.c
//! The STARTUPINFO a parent's CreateProcess hands its child, and what the child's GetStartupInfoA,
//! GetStartupInfoW and PEB ProcessParameters report from it.
//!
//! On Windows the parent builds the child's RTL_USER_PROCESS_PARAMETERS from the STARTUPINFO
//! (Wine: dlls/kernelbase/process.c create_process_params): the window fields, dwFlags, the
//! desktop and title, and the standard handles (the STARTUPINFO's with STARTF_USESTDHANDLES, else
//! the parent's own unless DETACHED_PROCESS or CREATE_NEW_CONSOLE; INVALID_HANDLE_VALUE becomes
//! NULL). The handles reach the child with bInheritHandles, or for a console program started
//! without STARTF_USESTDHANDLES, never a console handle to a GUI program (dlls/ntdll/unix/env.c
//! create_startup_info); with bInheritHandles they keep their values, inherited or not
//! (server/process.c copy_handle_table; the test's HATTR_DANGLING), else they are duplicated
//! into the child (server/process.c create_process). The child's GetStartupInfoA/W read the
//! parameters (dlls/kernel32/kernel_main.c copy_startup_info, dlls/kernelbase/process.c
//! GetStartupInfoW).
//!
//! A child here is another host process (child.rs) that shares no handles with its parent, so
//! the parent writes these fields into the child's VAR, and the child reads them before its
//! program runs (seed_from_env, from console_inherit::seed_inherited_console). The handle values
//! are passed as values; GetStdHandle in the child stays the host's standard streams (the faked
//! line child.rs logs for STARTF_USESTDHANDLES).

use crate::kernel32::lock;
use runtime::Context;

/// The environment variable that carries the parent's startup information to the child.
pub(super) const VAR: &str = "THESEUS_STARTUPINFO";

const STARTF_USESTDHANDLES: u32 = 0x100;
const DETACHED_PROCESS: u32 = 0x8;
const CREATE_NEW_CONSOLE: u32 = 0x10;
const INVALID_HANDLE_VALUE: u32 = u32::MAX;
const IMAGE_SUBSYSTEM_WINDOWS_CUI: u16 = 3;
const STD_INPUT_HANDLE: u32 = -10i32 as u32;
const STD_OUTPUT_HANDLE: u32 = -11i32 as u32;
const STD_ERROR_HANDLE: u32 = -12i32 as u32;
/// sizeof(STARTUPINFOA) and sizeof(STARTUPINFOW) on x86.
const SIZE: usize = 68;
/// Where the standard handles start in a STARTUPINFO (GetStartupInfoW stores none without
/// STARTF_USESTDHANDLES).
const STD_AT: usize = 56;
/// A string read from the parent's STARTUPINFO is cut after this many units.
const MAX_UNITS: u32 = 0x8000;
/// The bits of VAR's console mask: hStdInput, hStdOutput, hStdError is a console handle.
const CONSOLE_BITS: [u32; 3] = [1, 2, 4];
/// RTL_USER_PROCESS_PARAMETERS: hStdInput is 8 bytes past ConsoleHandle (ConsoleFlags between).
const STD_PAST_CONSOLE_HANDLE: u32 = 8;

/// The startup information of this process, as its parent passed it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Startup {
    /// dwX, dwY, dwXSize, dwYSize, dwXCountChars, dwYCountChars, dwFillAttribute, dwFlags.
    numbers: [u32; 8],
    show: u16,
    /// hStdInput, hStdOutput, hStdError: the values in this process's parameters.
    std: [u32; 3],
    desktop: Option<Vec<u16>>,
    title: Option<Vec<u16>>,
}

impl Startup {
    fn flags(&self) -> u32 {
        let [.., flags] = self.numbers;
        flags
    }
}

struct Seeded {
    info: Startup,
    /// Guest copies of the strings, made by the first GetStartupInfo: the ANSI desktop and title,
    /// then the wide ones (0 for a NULL string).
    copies: Option<[u32; 4]>,
}

/// None in a process no CreateProcess started (or before seed): GetStartupInfo reports zeros.
static SEEDED: std::sync::Mutex<Option<Seeded>> = std::sync::Mutex::new(None);

fn seeded() -> std::sync::MutexGuard<'static, Option<Seeded>> {
    SEEDED.lock().unwrap_or_else(|e| e.into_inner())
}

fn read_u32(b: &[u8], at: usize) -> u32 {
    b.get(at..at.saturating_add(4))
        .and_then(|s| s.try_into().ok())
        .map(u32::from_le_bytes)
        .unwrap_or(0)
}

/// A NUL-terminated string at `p` (ANSI, or UTF-16 with `wide`), as UTF-16; None for NULL.
fn read_string(ctx: &Context, p: u32, wide: bool) -> Option<Vec<u16>> {
    if p == 0 {
        return None;
    }
    if !wide {
        let bytes = crate::guest::cstr(&ctx.memory, p).unwrap_or_default();
        return Some(
            bytes
                .iter()
                .take(MAX_UNITS as usize)
                .map(|&b| super::cp1252_to_unicode(b))
                .collect(),
        );
    }
    let mut units = Vec::new();
    for i in 0..MAX_UNITS {
        let at = i.checked_mul(2).and_then(|o| p.checked_add(o));
        let u = at
            .and_then(|at| crate::guest::bytes(&ctx.memory, at, 2))
            .and_then(|b| b.try_into().ok())
            .map(u16::from_le_bytes)
            .unwrap_or(0);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    Some(units)
}

/// Whether `h` is a handle of this process's console (Wine: is_console_handle, the console
/// driver answering IOCTL_CONDRV_GET_MODE).
fn is_console_handle(h: u32) -> bool {
    super::console::kind(h) != super::console::Kind::None
        && super::console::with_main(|_| ()).is_some()
}

fn string_token(s: &Option<Vec<u16>>) -> String {
    match s {
        None => "-".to_string(),
        Some(units) => {
            let mut t = String::from("s");
            for u in units {
                t.push_str(&format!("{u:04x}"));
            }
            t
        }
    }
}

fn parse_string(t: &str) -> Option<Option<Vec<u16>>> {
    if t == "-" {
        return Some(None);
    }
    let hex = t.strip_prefix('s')?;
    let mut units = Vec::new();
    for unit in hex.as_bytes().chunks(4) {
        if unit.len() != 4 {
            return None;
        }
        units.push(u16::from_str_radix(std::str::from_utf8(unit).ok()?, 16).ok()?);
    }
    Some(Some(units))
}

/// The child's VAR for a CreateProcess with `startup` (a STARTUPINFOA, or a STARTUPINFOW with
/// `wide`), its creation `flags` and bInheritHandles: the parameters the parent's kernelbase
/// builds, plus which handles are this console's and whether handles are inherited (the child
/// applies the rest of the rule: seed).
// provenance: wine-informed dlls/kernelbase/process.c create_process_params
// Wine: dlls/kernelbase/process.c create_process_params
pub(super) fn encode(
    ctx: &mut Context,
    startup: u32,
    wide: bool,
    flags: u32,
    inherit: bool,
) -> String {
    let raw = crate::guest::bytes(&ctx.memory, startup, SIZE)
        .map(<[u8]>::to_vec)
        .unwrap_or_else(|| vec![0; SIZE]);
    let mut numbers = [0u32; 8];
    for (i, n) in numbers.iter_mut().enumerate() {
        *n = read_u32(&raw, 16usize.saturating_add(i.saturating_mul(4)));
    }
    let show = (read_u32(&raw, 48) & 0xffff) as u16;
    // A desktop not given is the parent's own (the window station's).
    let desktop = match read_u32(&raw, 8) {
        0 => seeded().as_ref().and_then(|s| s.info.desktop.clone()),
        p => read_string(ctx, p, wide),
    };
    let title = read_string(ctx, read_u32(&raw, 12), wide);
    let [.., flags_field] = numbers;
    let mut std = if flags_field & STARTF_USESTDHANDLES != 0 {
        [read_u32(&raw, 56), read_u32(&raw, 60), read_u32(&raw, 64)]
    } else if flags & (DETACHED_PROCESS | CREATE_NEW_CONSOLE) == 0 {
        [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|n| super::file::GetStdHandle(ctx, n))
    } else {
        [0; 3]
    };
    for h in &mut std {
        if *h == INVALID_HANDLE_VALUE {
            *h = 0;
        }
    }
    let console = std
        .iter()
        .zip(CONSOLE_BITS)
        .filter(|&(&h, _)| is_console_handle(h))
        .fold(0u32, |m, (_, bit)| m | bit);
    let mut v = String::from("1");
    for n in numbers {
        v.push_str(&format!(" {n:x}"));
    }
    v.push_str(&format!(" {show:x}"));
    for h in std {
        v.push_str(&format!(" {h:x}"));
    }
    v.push_str(&format!(" {console:x} {}", u8::from(inherit)));
    v.push(' ');
    v.push_str(&string_token(&desktop));
    v.push(' ');
    v.push_str(&string_token(&title));
    v
}

/// The fields of VAR's value `v`: the parameters, the console handles' mask and bInheritHandles.
fn parse(v: &str) -> Option<(Startup, u32, bool)> {
    let t: Vec<&str> = v.split(' ').collect();
    if t.len() != 17 || t.first() != Some(&"1") {
        return None;
    }
    let hex = |i: usize| -> Option<u32> { u32::from_str_radix(t.get(i)?, 16).ok() };
    let mut numbers = [0u32; 8];
    for (i, n) in numbers.iter_mut().enumerate() {
        *n = hex(i.checked_add(1)?)?;
    }
    let show = u16::try_from(hex(9)?).ok()?;
    let std = [hex(10)?, hex(11)?, hex(12)?];
    let console = hex(13)?;
    let inherit = match hex(14)? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let desktop = parse_string(t.get(15)?)?;
    let title = parse_string(t.get(16)?)?;
    let info = Startup {
        numbers,
        show,
        std,
        desktop,
        title,
    };
    Some((info, console, inherit))
}

/// This process's startup information from VAR's value `v`, `cui` when its image is a console
/// program: the standard handles it gets go into its parameters (the PEB's, when it has one).
/// False if `v` isn't one.
// provenance: wine-informed dlls/ntdll/unix/env.c create_startup_info
// Wine: dlls/ntdll/unix/env.c create_startup_info (the handles passed with bInheritHandles, or to a
// CUI image without STARTF_USESTDHANDLES; a console handle only to a CUI image) and
// server/process.c create_process (kept with bInheritHandles, else duplicated)
pub(super) fn seed(ctx: &mut Context, v: &str, cui: bool) -> bool {
    let Some((mut info, console, inherit)) = parse(v) else {
        return false;
    };
    let usestd = info.flags() & STARTF_USESTDHANDLES != 0;
    let passed = inherit || (cui && !usestd);
    if passed && !inherit && info.std.iter().any(|&h| h != 0) {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess without bInheritHandles: the standard handles a console child gets as duplicates (Windows) are NULL here (a child shares no handles)"
        );
    }
    for (h, bit) in info.std.iter_mut().zip(CONSOLE_BITS) {
        let is_console = console & bit != 0;
        if !(inherit && (cui || !is_console)) {
            *h = 0;
        }
    }
    if info.title.is_none() {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess without STARTUPINFO.lpTitle: the child's GetStartupInfo lpTitle is NULL (Wine: the image's path; older Windows: NULL)"
        );
    }
    if let Some(at) = super::process::console_handle_addr(ctx)
        .and_then(|a| a.checked_add(STD_PAST_CONSOLE_HANDLE))
    {
        let bytes: Vec<u8> = info.std.iter().flat_map(|h| h.to_le_bytes()).collect();
        if !crate::guest::write_bytes(&mut ctx.memory, at, &bytes) {
            log::error!("{VAR}: the PEB's ProcessParameters at {at:#x} aren't in memory");
        }
    }
    *seeded() = Some(Seeded { info, copies: None });
    true
}

/// At the start of a child process: its startup information, if a parent passed one in VAR.
pub(super) fn seed_from_env(ctx: &mut Context) {
    let Some(v) = host::env_var(VAR) else {
        return;
    };
    let cui = super::console_inherit::own_subsystem(ctx) == Some(IMAGE_SUBSYSTEM_WINDOWS_CUI);
    if !seed(ctx, &v, cui) {
        log::warn!("{VAR}={v:?}: not startup information; GetStartupInfo reports none");
    }
}

/// A guest copy of `s` (ANSI, or UTF-16 with `wide`) on the process heap; 0 for None or when
/// the heap can't hold it.
fn copy_string(ctx: &mut Context, s: &Option<Vec<u16>>, wide: bool) -> u32 {
    let Some(units) = s else {
        return 0;
    };
    let bytes: Vec<u8> = if wide {
        units
            .iter()
            .chain(std::iter::once(&0))
            .flat_map(|u| u.to_le_bytes())
            .collect()
    } else {
        units
            .iter()
            .map(|&u| super::unicode_to_cp1252(u).unwrap_or(b'?'))
            .chain(std::iter::once(0))
            .collect()
    };
    let Ok(len) = u32::try_from(bytes.len()) else {
        return 0;
    };
    let addr = lock().process_heap.alloc(&mut ctx.memory, len);
    if addr == 0 || !crate::guest::write_bytes(&mut ctx.memory, addr, &bytes) {
        log::error!("GetStartupInfo: no heap for a {len}-byte string");
        return 0;
    }
    addr
}

/// What GetStartupInfoA (`wide` false) or GetStartupInfoW stores, and how many bytes of it: all
/// 68, but GetStartupInfoW leaves the handles alone without STARTF_USESTDHANDLES, where
/// GetStartupInfoA reports INVALID_HANDLE_VALUE. cbReserved2 and lpReserved2 are 0: a child gets
/// none of its parent's C runtime descriptors (it shares no handles).
// provenance: wine-informed dlls/kernel32/kernel_main.c copy_startup_info
// Wine: dlls/kernel32/kernel_main.c copy_startup_info (GetStartupInfoA's copy) and
// dlls/kernelbase/process.c GetStartupInfoW
pub(super) fn startup_info(ctx: &mut Context, wide: bool) -> ([u8; SIZE], usize) {
    let (info, copies) = match seeded().as_ref() {
        Some(s) => (s.info.clone(), s.copies),
        None => (Startup::default(), Some([0; 4])),
    };
    let copies = match copies {
        Some(c) => c,
        None => {
            let c = [
                copy_string(ctx, &info.desktop, false),
                copy_string(ctx, &info.title, false),
                copy_string(ctx, &info.desktop, true),
                copy_string(ctx, &info.title, true),
            ];
            if let Some(s) = seeded().as_mut() {
                s.copies = Some(c);
            }
            c
        }
    };
    let [a_desktop, a_title, w_desktop, w_title] = copies;
    let (desktop, title) = if wide {
        (w_desktop, w_title)
    } else {
        (a_desktop, a_title)
    };
    let usestd = info.flags() & STARTF_USESTDHANDLES != 0;
    let std = if usestd {
        info.std
    } else {
        [INVALID_HANDLE_VALUE; 3]
    };
    let mut fields = vec![SIZE as u32, 0, desktop, title];
    fields.extend_from_slice(&info.numbers);
    // wShowWindow, then cbReserved2 (0) in the same dword; lpReserved2 (NULL).
    fields.push(u32::from(info.show));
    fields.push(0);
    fields.extend_from_slice(&std);
    let mut out = [0u8; SIZE];
    for (dst, f) in out.chunks_mut(4).zip(&fields) {
        dst.copy_from_slice(&f.to_le_bytes());
    }
    let len = if wide && !usestd { STD_AT } else { SIZE };
    (out, len)
}
