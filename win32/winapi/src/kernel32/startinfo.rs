// provenance-file: wine-informed dlls/kernelbase/process.c; dlls/kernel32/kernel_main.c; dlls/ntdll/unix/env.c; dlls/ntdll/env.c; dlls/msvcrt/file.c; server/process.c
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
//!
//! lpReserved2/cbReserved2 (the C runtime's block of inherited descriptors, which msvcrt's
//! _spawn* and system() always pass) reach the child as they are, as Wine's
//! create_process_params copies them into RuntimeInfo (runtimeW), whatever bInheritHandles. The
//! block is a count, that many flag bytes, then that many handles (Wine: dlls/msvcrt/file.c
//! msvcrt_create_io_inherit_block). On Windows the child inherits those handles with their
//! values; here it shares none, and both processes number their handles from 0x1000, so a value
//! in the block would sooner or later be one of the child's own objects, and a C runtime that
//! took it at its start would write into that file (issue 2736). So the child never gives out a
//! value its block names (startinfo_block.rs adopt, Handles::never_issue): there it stays what
//! it is on Windows in a child that didn't inherit the handle, an invalid handle. GetFileType answers
//! FILE_TYPE_UNKNOWN for it, a C runtime's start skips the descriptor (Wine: dlls/msvcrt/file.c
//! msvcrt_init_io) and opens 0, 1 and 2 on GetStdHandle; reads and writes through it fail with
//! ERROR_INVALID_HANDLE. The console's three handles are the same numbers in every process, so
//! those entries do work in the child. That the parent's own files and pipes aren't inherited is
//! logged with faked! (startinfo_block.rs, which has the details).
//!
//! VAR must fit one environment string (Linux's MAX_ARG_STRLEN, else the spawn fails with
//! E2BIG): a description longer than MAX_VALUE has its title and desktop cut (logged with
//! faked!). The block is never cut: the longest one (cbReserved2 is a WORD) takes two thirds of
//! the string in base64.

use crate::kernel32::lock;
use runtime::Context;

/// The environment variable that carries the parent's startup information to the child.
pub(super) const VAR: &str = "THESEUS_STARTUPINFO";
/// The first token of VAR's value: its format (2: with the C runtime's block).
const VERSION: &str = "2";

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
/// sizeof(STARTUPINFOA) and sizeof(STARTUPINFOW) on x64, and where hStdInput is there (the
/// pointers and handles are 8 bytes; offsets from mingw's processthreadsapi.h declaration).
const SIZE64: usize = 104;
const STD_AT64: usize = 80;
/// lpReserved, lpDesktop, lpTitle and lpReserved2: (x86 offset, x64 offset).
const POINTERS: [(usize, usize); 4] = [(4, 8), (8, 16), (12, 24), (52, 72)];
/// hStdInput, hStdOutput and hStdError: (x86 offset, x64 offset).
const HANDLES: [(usize, usize); 3] = [(56, 80), (60, 88), (64, 96)];
/// The nine DWORDs from dwX to wShowWindow and cbReserved2 are together in both layouts, from
/// these offsets.
const DWORDS: usize = 9;
const DWORDS_AT: usize = 16;
const DWORDS_AT64: usize = 32;
/// A string read from the parent's STARTUPINFO is cut after this many units.
const MAX_UNITS: u32 = 0x8000;
/// The bits of VAR's console mask: hStdInput, hStdOutput, hStdError is a console handle.
const CONSOLE_BITS: [u32; 3] = [1, 2, 4];
/// RTL_USER_PROCESS_PARAMETERS: hStdInput is 8 bytes past ConsoleHandle (ConsoleFlags between).
const STD_PAST_CONSOLE_HANDLE: u32 = 8;
/// RTL_USER_PROCESS_PARAMETERS past ConsoleHandle (process.rs asserts the offsets): dwX..dwFlags
/// (params + 76), wShowWindow (a dword, + 108), WindowTitle (+ 112) and Desktop (+ 120), each a
/// UNICODE_STRING (Length, MaximumLength, Buffer); PARAMS_LEN covers them all.
const NUMBERS_PAST_CONSOLE_HANDLE: u32 = 60;
const SHOW_PAST_CONSOLE_HANDLE: u32 = 92;
const TITLE_PAST_CONSOLE_HANDLE: u32 = 96;
const DESKTOP_PAST_CONSOLE_HANDLE: u32 = 104;
/// RuntimeInfo (params + 136, past ShellInfo): Length, MaximumLength, Buffer; not a string.
const RUNTIME_PAST_CONSOLE_HANDLE: u32 = 120;
const PARAMS_LEN: usize = 128;
/// The longest UNICODE_STRING Length that leaves room for its NUL in MaximumLength.
const MAX_STRING_BYTES: u16 = 0xfffc;
/// The longest VAR value: one environment string ("THESEUS_STARTUPINFO=value" and its NUL) is
/// at most Linux's MAX_ARG_STRLEN (32 pages, 128 KiB), with room to spare.
const MAX_VALUE: usize = 0x2_0000 - 0x100;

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
    /// then the wide ones (0 for a NULL string). The ProcessParameters hold wide copies of their
    /// own, from seed.
    copies: Option<[u32; 4]>,
    /// cbReserved2 and lpReserved2: the parent's block, copied to the process heap by seed
    /// (0 and NULL without one).
    runtime: (u16, u32),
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

fn put(out: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(dst) = out.get_mut(at..at.saturating_add(bytes.len())) {
        for (d, b) in dst.iter_mut().zip(bytes) {
            *d = *b;
        }
    }
}

/// An x86 STARTUPINFO's fields in the x64 layout.
fn widen(s: &[u8; SIZE]) -> [u8; SIZE64] {
    let mut out = [0u8; SIZE64];
    put(&mut out, 0, &(SIZE64 as u32).to_le_bytes());
    for (from, to) in POINTERS {
        put(&mut out, to, &u64::from(read_u32(s, from)).to_le_bytes());
    }
    for i in 0..DWORDS {
        let at = i.saturating_mul(4);
        let value = read_u32(s, DWORDS_AT.saturating_add(at));
        put(
            &mut out,
            DWORDS_AT64.saturating_add(at),
            &value.to_le_bytes(),
        );
    }
    for (from, to) in HANDLES {
        let h = crate::guest::handle64(read_u32(s, from));
        put(&mut out, to, &h.to_le_bytes());
    }
    out
}

/// An x64 STARTUPINFO's fields in the x86 layout: the low half of each pointer and handle.
fn narrow(s: &[u8]) -> [u8; SIZE] {
    let mut out = [0u8; SIZE];
    put(&mut out, 0, &(SIZE as u32).to_le_bytes());
    for (to, from) in POINTERS.into_iter().chain(HANDLES) {
        put(&mut out, to, &read_u32(s, from).to_le_bytes());
    }
    for i in 0..DWORDS {
        let at = i.saturating_mul(4);
        let value = read_u32(s, DWORDS_AT64.saturating_add(at));
        put(&mut out, DWORDS_AT.saturating_add(at), &value.to_le_bytes());
    }
    out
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

/// The length of string_token(s).
fn string_token_len(s: &Option<Vec<u16>>) -> usize {
    s.as_ref()
        .map_or(1, |u| u.len().saturating_mul(4).saturating_add(1))
}

/// Shortens what VAR carries until its value fits MAX_VALUE with `fixed` bytes before them (the
/// separator included): the longer of the title and the desktop is halved, each step logged.
fn fit(fixed: usize, desktop: &mut Option<Vec<u16>>, title: &mut Option<Vec<u16>>) {
    let total = |d: &Option<Vec<u16>>, t: &Option<Vec<u16>>| {
        fixed
            .saturating_add(string_token_len(d))
            .saturating_add(string_token_len(t))
    };
    while total(desktop, title) > MAX_VALUE {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess: STARTUPINFO.lpTitle/lpDesktop too long for the child's environment string (MAX_ARG_STRLEN); the child's are cut"
        );
        let dl = desktop.as_ref().map_or(0, Vec::len);
        let tl = title.as_ref().map_or(0, Vec::len);
        let longer = if dl > tl {
            desktop.as_mut()
        } else {
            title.as_mut()
        };
        match longer {
            Some(units) if !units.is_empty() => {
                let half = units.len().checked_div(2).unwrap_or(0);
                units.truncate(half);
            }
            // Nothing left to cut (cannot happen: `fixed`, even with the longest block, is
            // well under MAX_VALUE).
            _ => break,
        }
    }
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
    let long = ctx.cpu.long_mode();
    let raw = crate::guest::bytes(&ctx.memory, startup, if long { SIZE64 } else { SIZE })
        .map(|b| if long { narrow(b).to_vec() } else { b.to_vec() })
        .unwrap_or_else(|| vec![0; SIZE]);
    let mut numbers = [0u32; 8];
    for (i, n) in numbers.iter_mut().enumerate() {
        *n = read_u32(&raw, 16usize.saturating_add(i.saturating_mul(4)));
    }
    let show = (read_u32(&raw, 48) & 0xffff) as u16;
    // A desktop not given is the parent's own (the window station's).
    let mut desktop = match read_u32(&raw, 8) {
        0 => seeded().as_ref().and_then(|s| s.info.desktop.clone()),
        p => read_string(ctx, p, wide),
    };
    let mut title = read_string(ctx, read_u32(&raw, 12), wide);
    // cbReserved2 (the WORD past wShowWindow) and lpReserved2: the C runtime's block.
    let block =
        super::startinfo_block::read(ctx, (read_u32(&raw, 48) >> 16) as u16, read_u32(&raw, 52));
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
    let mut v = String::from(VERSION);
    for n in numbers {
        v.push_str(&format!(" {n:x}"));
    }
    v.push_str(&format!(" {show:x}"));
    for h in std {
        v.push_str(&format!(" {h:x}"));
    }
    v.push_str(&format!(" {console:x} {} ", u8::from(inherit)));
    v.push_str(&super::startinfo_block::token(block.as_deref()));
    fit(v.len().saturating_add(2), &mut desktop, &mut title);
    v.push(' ');
    v.push_str(&string_token(&desktop));
    v.push(' ');
    v.push_str(&string_token(&title));
    v
}

/// The fields of VAR's value `v`: the parameters, the console handles' mask, bInheritHandles and
/// the C runtime's block.
fn parse(v: &str) -> Option<(Startup, u32, bool, Option<Vec<u8>>)> {
    let t: Vec<&str> = v.split(' ').collect();
    if t.len() != 18 || t.first() != Some(&VERSION) {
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
    let block = super::startinfo_block::parse_token(t.get(15)?)?;
    let desktop = parse_string(t.get(16)?)?;
    let title = parse_string(t.get(17)?)?;
    let info = Startup {
        numbers,
        show,
        std,
        desktop,
        title,
    };
    Some((info, console, inherit, block))
}

/// This process's startup information from VAR's value `v`, `cui` when its image is a console
/// program: the standard handles it gets go into its parameters (the PEB's, when it has one).
/// False if `v` isn't one.
// provenance: wine-informed dlls/ntdll/unix/env.c create_startup_info
// Wine: dlls/ntdll/unix/env.c create_startup_info (the handles passed with bInheritHandles, or to a
// CUI image without STARTF_USESTDHANDLES; a console handle only to a CUI image) and
// server/process.c create_process (kept with bInheritHandles, else duplicated)
pub(super) fn seed(ctx: &mut Context, v: &str, cui: bool) -> bool {
    let Some((mut info, console, inherit, block)) = parse(v) else {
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
    if inherit && info.std.iter().any(|&h| h != 0) {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess with bInheritHandles: the child's standard handles keep the parent's values, which name nothing in the child (a child shares no handles)"
        );
    }
    // Those values must go on naming nothing: one that came to name a file this process opens
    // later would send what it writes to its standard handle into that file (issue 2736's trap,
    // as for the handles in the C runtime's block below).
    super::startinfo_block::keep_out(info.std);
    if info.title.is_none() {
        crate::faked::faked!(
            kind: "differs",
            "kernel32",
            "CreateProcess without STARTUPINFO.lpTitle: the child's GetStartupInfo lpTitle is NULL (Wine: the image's path; older Windows: NULL)"
        );
    }
    // The C runtime's block, whatever bInheritHandles was: one copy, which the parameters'
    // RuntimeInfo and both GetStartupInfo point at.
    let runtime = block.map_or((0, 0), |b| super::startinfo_block::adopt(ctx, &b));
    if let Some(base) = super::process::console_handle_addr(ctx) {
        let title = copy_string(ctx, &info.title, true);
        let desktop = copy_string(ctx, &info.desktop, true);
        if !write_params(ctx, base, &info, title, desktop, runtime) {
            log::error!("{VAR}: the PEB's ProcessParameters at {base:#x} aren't in memory");
        }
    }
    *seeded() = Some(Seeded {
        info,
        copies: None,
        runtime,
    });
    true
}

/// A UNICODE_STRING (Length, MaximumLength, Buffer) for `s` at `buffer`: all zero for NULL.
fn unicode_string(s: &Option<Vec<u16>>, buffer: u32) -> [u8; 8] {
    let (len, max) = match s {
        Some(units) if buffer != 0 => {
            let len = u16::try_from(units.len().saturating_mul(2))
                .unwrap_or(MAX_STRING_BYTES)
                .min(MAX_STRING_BYTES);
            (len, len.saturating_add(2))
        }
        _ => (0, 0),
    };
    let mut out = [0u8; 8];
    for (dst, src) in out.iter_mut().zip(
        len.to_le_bytes()
            .into_iter()
            .chain(max.to_le_bytes())
            .chain(buffer.to_le_bytes()),
    ) {
        *dst = src;
    }
    out
}

/// The startup fields into the PEB's ProcessParameters whose ConsoleHandle is at `base`: the
/// standard handles, dwX..dwFlags, wShowWindow, the title and desktop (wide guest copies at
/// `title` and `desktop`, 0 for NULL), and RuntimeInfo (`runtime`: the byte count and address of
/// the C runtime's block, zeros for none), where Windows' parent puts them. False if they
/// aren't in guest memory.
// provenance: wine-informed dlls/kernelbase/process.c create_process_params
// Wine: dlls/kernelbase/process.c create_process_params (dwX..wShowWindow, WindowTitle, Desktop
// and the handles from the STARTUPINFO; runtimeW from cbReserved2 and lpReserved2);
// dlls/ntdll/unix/env.c (the child's RuntimeInfo: Length and MaximumLength both the byte count)
fn write_params(
    ctx: &mut Context,
    base: u32,
    info: &Startup,
    title: u32,
    desktop: u32,
    runtime: (u16, u32),
) -> bool {
    let (cb, block) = runtime;
    let runtime: Vec<u8> = cb
        .to_le_bytes()
        .into_iter()
        .chain(cb.to_le_bytes())
        .chain(block.to_le_bytes())
        .collect();
    let std: Vec<u8> = info.std.iter().flat_map(|h| h.to_le_bytes()).collect();
    let numbers: Vec<u8> = info
        .numbers
        .iter()
        .copied()
        .chain([u32::from(info.show)])
        .flat_map(u32::to_le_bytes)
        .collect();
    let mut ok = true;
    for (past, bytes) in [
        (STD_PAST_CONSOLE_HANDLE, std),
        (NUMBERS_PAST_CONSOLE_HANDLE, numbers),
        (
            TITLE_PAST_CONSOLE_HANDLE,
            unicode_string(&info.title, title).to_vec(),
        ),
        (
            DESKTOP_PAST_CONSOLE_HANDLE,
            unicode_string(&info.desktop, desktop).to_vec(),
        ),
        (RUNTIME_PAST_CONSOLE_HANDLE, runtime),
    ] {
        ok &= base
            .checked_add(past)
            .is_some_and(|at| crate::guest::write_bytes(&mut ctx.memory, at, &bytes));
    }
    ok
}

/// What GetStartupInfoW stores, read from the PEB's ProcessParameters as they are now (a program
/// that changes them sees the change: test_startupinfo), or None without them.
// provenance: wine-informed dlls/kernelbase/process.c GetStartupInfoW
// Wine: dlls/kernelbase/process.c GetStartupInfoW (each field from ProcessParameters; the handles
// only with STARTF_USESTDHANDLES; cbReserved2 is RuntimeInfo.MaximumLength and lpReserved2 its
// Buffer, NULL when MaximumLength is 0)
fn from_params(ctx: &Context) -> Option<([u8; SIZE], usize)> {
    let base = super::process::console_handle_addr(ctx)?;
    let p = crate::guest::bytes(&ctx.memory, base, PARAMS_LEN)?;
    let at = |past: u32| usize::try_from(past).map_or(0, |o| read_u32(p, o));
    let mut numbers = [0u32; 8];
    for (n, past) in numbers
        .iter_mut()
        .zip((NUMBERS_PAST_CONSOLE_HANDLE..).step_by(4))
    {
        *n = at(past);
    }
    let std = [0u32, 4, 8].map(|o| at(STD_PAST_CONSOLE_HANDLE.saturating_add(o)));
    let buffer = |past: u32| at(past.saturating_add(4));
    // RuntimeInfo's MaximumLength is the WORD past its Length.
    let runtime_max = (at(RUNTIME_PAST_CONSOLE_HANDLE) >> 16) as u16;
    Some(pack(
        buffer(DESKTOP_PAST_CONSOLE_HANDLE),
        buffer(TITLE_PAST_CONSOLE_HANDLE),
        numbers,
        at(SHOW_PAST_CONSOLE_HANDLE) & 0xffff,
        (runtime_max, buffer(RUNTIME_PAST_CONSOLE_HANDLE)),
        std,
        true,
    ))
}

/// A STARTUPINFO's 68 bytes, and how many of them GetStartupInfo stores: all, but GetStartupInfoW
/// (`wide`) leaves the handles alone without STARTF_USESTDHANDLES, where GetStartupInfoA reports
/// INVALID_HANDLE_VALUE. `runtime` is RuntimeInfo's MaximumLength and Buffer: cbReserved2, and
/// lpReserved2 unless the length is 0 (then NULL).
// provenance: wine-informed dlls/kernelbase/process.c GetStartupInfoW
// Wine: dlls/kernelbase/process.c GetStartupInfoW and dlls/kernel32/kernel_main.c
// copy_startup_info (cbReserved2 = RuntimeInfo.MaximumLength; lpReserved2 = MaximumLength ?
// Buffer : NULL)
fn pack(
    desktop: u32,
    title: u32,
    numbers: [u32; 8],
    show: u32,
    runtime: (u16, u32),
    std: [u32; 3],
    wide: bool,
) -> ([u8; SIZE], usize) {
    let [.., flags] = numbers;
    let usestd = flags & STARTF_USESTDHANDLES != 0;
    let std = if usestd {
        std
    } else {
        [INVALID_HANDLE_VALUE; 3]
    };
    let mut fields = vec![SIZE as u32, 0, desktop, title];
    fields.extend_from_slice(&numbers);
    // wShowWindow, then cbReserved2 in the same dword; lpReserved2.
    let (cb, block) = runtime;
    fields.push(show & 0xffff | u32::from(cb) << 16);
    fields.push(if cb != 0 { block } else { 0 });
    fields.extend_from_slice(&std);
    let mut out = [0u8; SIZE];
    for (dst, f) in out.chunks_mut(4).zip(&fields) {
        for (d, b) in dst.iter_mut().zip(f.to_le_bytes()) {
            *d = b;
        }
    }
    let len = if wide && !usestd { STD_AT } else { SIZE };
    (out, len)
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

/// GetStartupInfoA's (`wide` false) or GetStartupInfoW's store at the program's `at`, in the
/// program's layout (startup_info); false if it isn't guest memory.
pub(super) fn store_startup_info(ctx: &mut Context, at: u32, wide: bool) -> bool {
    let (info, len) = startup_info(ctx, wide);
    if !ctx.cpu.long_mode() {
        let info = info.get(..len).unwrap_or(&info);
        return crate::guest::write_bytes(&mut ctx.memory, at, info);
    }
    let info64 = widen(&info);
    let len = if len == SIZE { SIZE64 } else { STD_AT64 };
    let info64 = info64.get(..len).unwrap_or(&info64);
    crate::guest::write_bytes(&mut ctx.memory, at, info64)
}

/// What GetStartupInfoA (`wide` false) or GetStartupInfoW stores, and how many bytes of it: all
/// 68, but GetStartupInfoW leaves the handles alone without STARTF_USESTDHANDLES, where
/// GetStartupInfoA reports INVALID_HANDLE_VALUE. cbReserved2 and lpReserved2 are the C runtime's
/// block its parent passed (seed's copy; 0 and NULL without one). GetStartupInfoW reads the
/// PEB's ProcessParameters as they are now (from_params); GetStartupInfoA reports its copy of
/// what the process started with (Wine copies them once, at kernel32's start).
// provenance: wine-informed dlls/kernel32/kernel_main.c copy_startup_info
// Wine: dlls/kernel32/kernel_main.c copy_startup_info (GetStartupInfoA's copy) and
// dlls/kernelbase/process.c GetStartupInfoW
fn startup_info(ctx: &mut Context, wide: bool) -> ([u8; SIZE], usize) {
    if wide && let Some(out) = from_params(ctx) {
        return out;
    }
    let (info, copies, runtime) = match seeded().as_ref() {
        Some(s) => (s.info.clone(), s.copies, s.runtime),
        None => (Startup::default(), Some([0; 4]), (0, 0)),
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
    pack(
        desktop,
        title,
        info.numbers,
        u32::from(info.show),
        runtime,
        info.std,
        wide,
    )
}
