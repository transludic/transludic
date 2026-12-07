//! Native replacements of Storm's SCode (storm.dll, Blizzard's 1998 library: StarCraft).
//!
//! Storm compiles small blitter programs at run time (SCodeCompile, ordinal 331) into x86 in
//! heap memory and runs them over a rectangle (SCodeExecute, ordinal 334); SCodeDelete (332)
//! frees one. Theseus can only interpret generated code (runtime interp), which cost StarCraft a
//! fifth to a third of its time. The three functions are hooked (tc TC_HOOK at their
//! addresses): the compile still runs (its code stays the fallback), a program recognised from
//! its source text is remembered by handle, and an execute of one runs in Rust instead
//! (pixel-identical, and with the same registers stored back: THESEUS_SCODE_CHECK=1 compares
//! every execute against the translation). Others run translated, in the interpreter.
//!
//! The demo runs three: the exe's two translucency blends (DLG\effects.cpp) and SBltROP3's
//! copy. Installed when the program has a storm.dll whose three functions are the known ones
//! (their first bytes). THESEUS_SCODE=0 leaves them all to the translation;
//! THESEUS_SCODE_NATIVE=0 keeps the hooks but runs every program translated;
//! THESEUS_SCODE_LOG=1 logs each compile and the first execute of each program (with its code).

use runtime::Context;
use std::collections::HashMap;
use std::sync::Mutex;

/// RVAs of SCodeCompile, SCodeDelete, SCodeExecute in storm.dll (1998-06-11), with their first
/// bytes (position-independent ones).
const COMPILE: (u32, &str) = (0x5900, "81ec2c02000053558bac24400200005685ed577407c74500");
const DELETE: (u32, &str) = (0x6160, "568b74240885f6750d6a57");
const EXECUTE: (u32, &str) = (0x6250, "558bec83ec345356578b45088945fc8b4d0c8b51088955f8");
/// SBltROP3 (ordinal 313).
const SBLT: (u32, &str) = (
    0x1380,
    "558bec81ec9c000000535657837d10007e06837d14007f0ab801000000e933010000817d242000cc",
);

struct Addrs {
    compile: u32,
    delete: u32,
    execute: u32,
    sblt: u32,
}

static ADDRS: Mutex<Option<Addrs>> = Mutex::new(None);

/// The SCode programs run in Rust, by what they do. Registers in Storm's code: D = [edi]
/// (destination), S = [esi] (source), T = ebp (a 64 KB table), A = cl, B = dl, W = ax.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    /// `A=D B=S W1=A1 W2=B1 D=TW`: dst = T[dst + 256 * src] (the exe's translucency blends).
    BlendDS,
    /// `A=S B=D W1=A1 W2=B1 D=TW`: dst = T[src + 256 * dst].
    BlendSD,
    /// `D=S`: a copy.
    Copy,
}

/// Recognised compiled programs, by handle.
static PROGRAMS: Mutex<Option<HashMap<u32, Kind>>> = Mutex::new(None);

/// The program a compile's sources (one pixel at a time, four at a time) make, if it is one run
/// in Rust.
fn recognise(one: Option<&str>, four: Option<&str>) -> Option<Kind> {
    match (one, four) {
        (
            Some("4 W=0 1 A=D B=S W1=A1 W2=B1 D=TW"),
            Some(
                "4 W=0 A=D B=S W1=A1 W2=B1 C1=TW W1=A2 W2=B2 C2=TW W1=A3 W2=B3 C3=TW W1=A4 W2=B4 C4=TW D=C",
            ),
        ) => Some(Kind::BlendDS),
        (
            Some("4 W=0 1 A=S B=D W1=A1 W2=B1 D=TW"),
            Some(
                "4 W=0 A=S B=D W1=A1 W2=B1 C1=TW W1=A2 W2=B2 C2=TW W1=A3 W2=B3 C3=TW W1=A4 W2=B4 C4=TW D=C",
            ),
        ) => Some(Kind::BlendSD),
        (Some("# D=S"), Some("# D=S")) | (None, Some("4 D=S")) => Some(Kind::Copy),
        _ => None,
    }
}

fn native_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_SCODE_NATIVE").as_deref() != Some("0"))
}

/// THESEUS_SCODE_CHECK=1: every execute of a recognised program runs both ways (Rust, then the
/// translation from the same memory) and reports where the destination rows or the argument
/// block differ; the translation's result is kept.
fn check_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_SCODE_CHECK").as_deref() == Some("1"))
}

/// SCodeExecute's argument block.
struct Params {
    width: u32,
    height: u32,
    dst_advance: u32,
    src_advance: u32,
    dst: u32,
    src: u32,
    ebp: u32,
    ecx: u32,
    edx: u32,
    ebx: u32,
}

impl Params {
    fn read(ctx: &Context, p: u32) -> Params {
        let r = |o: u32| ctx.memory.read::<u32>(p + o);
        Params {
            width: r(0x8),
            height: r(0xc),
            dst_advance: r(0x10),
            src_advance: r(0x14),
            dst: r(0x18),
            src: r(0x1c),
            ebp: r(0x20),
            ecx: r(0x24),
            edx: r(0x28),
            ebx: r(0x2c),
        }
    }

    /// Each row's first destination byte.
    fn dst_rows(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.height).map(|y| {
            self.dst
                .wrapping_add(y.wrapping_mul(self.width.wrapping_add(self.dst_advance)))
        })
    }
}

/// Run program `kind` over the rectangle `p` describes; returns the final ecx, edx and ebx
/// (which SCodeExecute stores back into the block).
///
/// Storm's compiled rows (handle flag 0x40000) run the one-pixel code up to the first
/// destination's dword alignment, then the four-pixel code, then one-pixel code for the rest,
/// with that split for every row. The blends' four-pixel code loads A (ecx) and B (edx) as
/// dwords and builds C (ebx) a byte at a time; the one-pixel code only sets cl and dl. The
/// registers end as that leaves them.
fn run_native(ctx: &mut Context, kind: Kind, p: &Params) -> (u32, u32, u32) {
    let (mut ecx, mut edx, mut ebx) = (p.ecx, p.edx, p.ebx);
    let mem = &mut ctx.memory.bytes;
    let w = p.width as usize;
    let head = ((4 - (p.dst & 3)) & 3).min(p.width) as usize;
    let (quads, tail) = ((w - head) / 4, (w - head) % 4);
    // Guest addresses: a row advance is a 32-bit add (a negative pitch wraps), widened only to
    // index (as usize, a negative u32 advance would add 4 GB on a 64-bit host).
    let (mut dst32, mut src32) = (p.dst, p.src);
    let t = p.ebp as usize;
    for _ in 0..p.height {
        let (dst, src) = (runtime::fold(dst32) as usize, runtime::fold(src32) as usize);
        match kind {
            Kind::Copy => mem.copy_within(src..src + w, dst),
            Kind::BlendDS | Kind::BlendSD => {
                let ds = kind == Kind::BlendDS;
                let one = |mem: &mut [u8], i: usize, ecx: &mut u32, edx: &mut u32| {
                    let (d, s) = (mem[dst + i], mem[src + i]);
                    let (a, b) = if ds { (d, s) } else { (s, d) };
                    mem[dst + i] = mem[t + (a as usize | (b as usize) << 8)];
                    *ecx = *ecx & !0xff | a as u32;
                    *edx = *edx & !0xff | b as u32;
                };
                for i in 0..head {
                    one(mem, i, &mut ecx, &mut edx);
                }
                for q in 0..quads {
                    let i = head + 4 * q;
                    let d = u32::from_le_bytes(mem[dst + i..][..4].try_into().unwrap());
                    let s = u32::from_le_bytes(mem[src + i..][..4].try_into().unwrap());
                    let (a, b) = if ds { (d, s) } else { (s, d) };
                    let mut c = [0u8; 4];
                    for (k, c) in c.iter_mut().enumerate() {
                        let idx =
                            (a >> (8 * k)) as u8 as usize | ((b >> (8 * k)) as u8 as usize) << 8;
                        *c = mem[t + idx];
                    }
                    mem[dst + i..][..4].copy_from_slice(&c);
                    (ecx, edx, ebx) = (a, b, u32::from_le_bytes(c));
                }
                for i in head + 4 * quads..head + 4 * quads + tail {
                    one(mem, i, &mut ecx, &mut edx);
                }
            }
        }
        dst32 = dst32.wrapping_add(p.width).wrapping_add(p.dst_advance);
        src32 = src32.wrapping_add(p.width).wrapping_add(p.src_advance);
    }
    (ecx, edx, ebx)
}

fn log_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| host::env_var("THESEUS_SCODE_LOG").as_deref() == Some("1"))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Register the replacements if the program's storm.dll is the known one.
pub fn install(ctx: &Context) {
    if host::env_var("THESEUS_SCODE").as_deref() == Some("0") {
        return;
    }
    let Some(storm) = crate::program::find_by_name("storm.dll") else {
        return;
    };
    let base = storm.base;
    let matches = |(rva, want): (u32, &str)| {
        let n = want.len() / 2;
        hex(&ctx.memory.bytes[(base + rva) as usize..][..n]) == want
    };
    if !(matches(COMPILE) && matches(DELETE) && matches(EXECUTE) && matches(SBLT)) {
        log::info!("storm: not the known storm.dll, SCode stays translated");
        return;
    }
    *ADDRS.lock().unwrap() = Some(Addrs {
        compile: base + COMPILE.0,
        delete: base + DELETE.0,
        execute: base + EXECUTE.0,
        sblt: base + SBLT.0,
    });
    runtime::register_lifted(&[
        (base + COMPILE.0, compile as runtime::Lifted),
        (base + DELETE.0, delete as runtime::Lifted),
        (base + EXECUTE.0, execute as runtime::Lifted),
        (base + SBLT.0, sblt as runtime::Lifted),
    ]);
    log::info!("storm: SCode hooks at {:#x}", base);
}

fn addrs() -> (u32, u32, u32) {
    let a = ADDRS.lock().unwrap();
    let a = a.as_ref().unwrap();
    (a.compile, a.delete, a.execute)
}

fn arg(ctx: &Context, i: u32) -> u32 {
    ctx.memory.read::<u32>(ctx.cpu.regs.esp + 4 + 4 * i)
}

/// A printable C string at `addr`, if it looks like one.
fn probe_str(ctx: &Context, addr: u32) -> Option<String> {
    if addr < 0x10000 || addr as usize >= ctx.memory.bytes.len() {
        return None;
    }
    let bytes = &ctx.memory.bytes[addr as usize..];
    let end = bytes.iter().take(512).position(|&b| b == 0)?;
    let s = &bytes[..end];
    (end > 0 && s.iter().all(|&b| (0x20..0x7f).contains(&b)))
        .then(|| String::from_utf8_lossy(s).into_owned())
}

fn compile(ctx: &mut Context) -> u32 {
    let args: Vec<u32> = (0..6).map(|i| arg(ctx, i)).collect();
    let caller = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    let (compile, _, _) = addrs();
    let ret = runtime::run_translated(ctx, compile);
    if ctx.cpu.regs.eax != 0 && args[5] != 0 {
        let handle = ctx.memory.read::<u32>(args[5]);
        let kind = recognise(
            probe_str(ctx, args[0]).as_deref(),
            probe_str(ctx, args[1]).as_deref(),
        );
        let mut programs = PROGRAMS.lock().unwrap();
        let programs = programs.get_or_insert_with(HashMap::new);
        match kind {
            Some(k) => {
                programs.insert(handle, k);
            }
            None => {
                programs.remove(&handle);
            }
        }
    }
    if log_on() {
        let strs: Vec<String> = args
            .iter()
            .map(|&a| probe_str(ctx, a).map_or(format!("{a:#x}"), |s| format!("{a:#x} {s:?}")))
            .collect();
        let handle = if args[5] != 0 {
            ctx.memory.read::<u32>(args[5])
        } else {
            0
        };
        log::warn!(
            "SCodeCompile from {caller:#x}: ({}) = {:#x} handle {handle:#x}",
            strs.join(", "),
            ctx.cpu.regs.eax
        );
    }
    ret
}

fn delete(ctx: &mut Context) -> u32 {
    let handle = arg(ctx, 0);
    if let Some(p) = PROGRAMS.lock().unwrap().as_mut() {
        p.remove(&handle);
    }
    let (_, delete, _) = addrs();
    runtime::run_translated(ctx, delete)
}

fn execute(ctx: &mut Context) -> u32 {
    crate::user32::script::take_snap(&ctx.memory.bytes);
    let handle = arg(ctx, 0);
    let params = arg(ctx, 1);
    let kind = native_on()
        .then(|| PROGRAMS.lock().unwrap().as_ref()?.get(&handle).copied())
        .flatten()
        // Rows in pairs (flag 0x4000000: odd rows advance by another amount) stay translated.
        .filter(|_| ctx.memory.read::<u32>(handle + 0x8) & 0x400_0000 == 0);
    if let Some(kind) = kind {
        let p = Params::read(ctx, params);
        if check_on() {
            return check(ctx, kind, &p, handle, params);
        }
        let (ecx, edx, ebx) = run_native(ctx, kind, &p);
        return finish(ctx, params, ecx, edx, ebx);
    }
    let caller = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    let first = log_on() && {
        static SEEN: Mutex<Vec<u32>> = Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap();
        !seen.contains(&handle) && {
            seen.push(handle);
            true
        }
    };
    let p_before = first.then(|| hex(&ctx.memory.bytes[params as usize..][..0x40]));
    let (_, _, execute) = addrs();
    let ret = runtime::run_translated(ctx, execute);
    if let Some(p) = p_before {
        let h = hex(&ctx.memory.bytes[handle as usize..][..0x60]);
        log::warn!(
            "SCodeExecute from {caller:#x}: handle {handle:#x} [{h}] params {params:#x} [{p}]"
        );
        let base = ctx.memory.read::<u32>(handle + 0x14);
        let code = hex(&ctx.memory.bytes[base as usize..][..768]);
        log::warn!("SCode code {handle:#x} at {base:#x}: {code}");
        // The entry this execute used (per width and alignment), and the code there.
        let entry = ctx.memory.read::<u32>(handle + 0x10);
        let code = hex(&ctx.memory.bytes[entry as usize..][..512]);
        log::warn!("SCode entry {handle:#x} at {entry:#x}: {code}");
    }
    ret
}

/// SCodeExecute's end: the program's ecx, edx and ebx stored back into the block, eax = 1,
/// `ret 8` (ebx itself is restored: callee-saved).
fn finish(ctx: &mut Context, params: u32, ecx: u32, edx: u32, ebx: u32) -> u32 {
    ctx.memory.write::<u32>(params + 0x24, ecx);
    ctx.memory.write::<u32>(params + 0x28, edx);
    ctx.memory.write::<u32>(params + 0x2c, ebx);
    let regs = &mut ctx.cpu.regs;
    regs.ecx = ecx;
    regs.edx = edx;
    regs.eax = 1;
    let ret = ctx.memory.read::<u32>(regs.esp);
    regs.esp += 12;
    ret
}

/// THESEUS_SCODE_CHECK: Rust, then the translation from the same memory; compare.
fn check(ctx: &mut Context, kind: Kind, p: &Params, handle: u32, params: u32) -> u32 {
    let w = p.width as usize;
    let rows: Vec<u32> = p.dst_rows().collect();
    let save = |ctx: &Context| -> Vec<u8> {
        let mut v: Vec<u8> = Vec::with_capacity(rows.len() * w + 0x40);
        for &r in &rows {
            v.extend_from_slice(&ctx.memory.bytes[r as usize..][..w]);
        }
        v.extend_from_slice(&ctx.memory.bytes[params as usize..][..0x40]);
        v
    };
    let restore = |ctx: &mut Context, v: &[u8]| {
        for (i, &r) in rows.iter().enumerate() {
            ctx.memory.bytes[r as usize..][..w].copy_from_slice(&v[i * w..][..w]);
        }
        ctx.memory.bytes[params as usize..][..0x40].copy_from_slice(&v[rows.len() * w..]);
    };
    let before = save(ctx);
    let esp = ctx.cpu.regs.esp;
    let (ecx, edx, ebx) = run_native(ctx, kind, p);
    ctx.memory.write::<u32>(params + 0x24, ecx);
    ctx.memory.write::<u32>(params + 0x28, edx);
    ctx.memory.write::<u32>(params + 0x2c, ebx);
    let native = save(ctx);
    restore(ctx, &before);
    let (_, _, execute) = addrs();
    let ret = runtime::run_translated(ctx, execute);
    let translated = save(ctx);
    static CHECKS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = CHECKS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let pixels = rows.len() * w;
    let diff_px = (0..pixels).filter(|&i| native[i] != translated[i]).count();
    let diff_block: Vec<usize> = (0..0x40)
        .filter(|&i| native[pixels + i] != translated[pixels + i])
        .collect();
    if diff_px != 0 || !diff_block.is_empty() {
        log::warn!(
            "SCode check {n}: handle {handle:#x} {kind:?} {}x{}: {diff_px} pixels differ, block bytes {diff_block:?} (esp {esp:#x})",
            p.width,
            p.height
        );
    } else if n % 500 == 0 {
        log::warn!(
            "SCode check {n}: handle {handle:#x} {kind:?} {}x{} identical",
            p.width,
            p.height
        );
    }
    ret
}

/// SBltROP3(dst, src, width, height, dst pitch, src pitch, pattern, rop): its fast path in Rust.
/// For SRCCOPY and PATCOPY with the destination and width in whole dwords and a width up to
/// 640, Storm jumps into precompiled row code (one entry per width): a copy, or the pattern
/// dword stored, four bytes at a time, front to back. Every other case is left to the
/// translation (which compiles a program for SCodeExecute).
fn sblt(ctx: &mut Context) -> u32 {
    crate::user32::script::take_snap(&ctx.memory.bytes);
    const SRCCOPY: u32 = 0xcc0020;
    const PATCOPY: u32 = 0xf00021;
    let a: Vec<u32> = (0..8).map(|i| arg(ctx, i)).collect();
    let (dst, src, width, height, dpitch, spitch, pattern, rop) =
        (a[0], a[1], a[2] as i32, a[3] as i32, a[4], a[5], a[6], a[7]);
    let fast = native_on()
        && width > 0
        && height > 0
        && (rop == SRCCOPY || rop == PATCOPY)
        && (dst | width as u32) & 3 == 0
        && width <= 0x280;
    if !fast {
        let sblt = ADDRS.lock().unwrap().as_ref().unwrap().sblt;
        return runtime::run_translated(ctx, sblt);
    }
    let w = width as usize;
    let rows: Vec<usize> = (0..height as u32)
        .map(|y| dst.wrapping_add(y.wrapping_mul(dpitch)) as usize)
        .collect();
    let save = |ctx: &Context| -> Vec<u8> {
        rows.iter()
            .flat_map(|&r| ctx.memory.bytes[r..][..w].to_vec())
            .collect()
    };
    let before = check_on().then(|| save(ctx));
    sblt_rows(
        ctx,
        dst,
        src,
        w,
        height,
        dpitch,
        spitch,
        pattern,
        rop == SRCCOPY,
    );
    if let Some(before) = before {
        let native = save(ctx);
        for (i, &r) in rows.iter().enumerate() {
            ctx.memory.bytes[r..][..w].copy_from_slice(&before[i * w..][..w]);
        }
        let sblt = ADDRS.lock().unwrap().as_ref().unwrap().sblt;
        let ret = runtime::run_translated(ctx, sblt);
        let translated = save(ctx);
        let diff = native
            .iter()
            .zip(&translated)
            .filter(|(a, b)| a != b)
            .count();
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if diff != 0 {
            log::warn!("SBltROP3 check {n}: rop {rop:#x} {width}x{height}: {diff} pixels differ");
        } else if n % 500 == 0 {
            log::warn!("SBltROP3 check {n}: rop {rop:#x} {width}x{height} identical");
        }
        return ret;
    }
    // The translation's registers at its return: eax 1, ecx the pattern, edx the row count
    // run down to 0 (ebx, esi, edi, ebp restored).
    let regs = &mut ctx.cpu.regs;
    regs.eax = 1;
    regs.ecx = pattern;
    regs.edx = 0;
    let ret = ctx.memory.read::<u32>(regs.esp);
    regs.esp += 4 + 32;
    ret
}

/// SBltROP3's fast rows: a copy or the pattern dword, four bytes at a time, front to back.
#[allow(clippy::too_many_arguments)]
fn sblt_rows(
    ctx: &mut Context,
    dst: u32,
    src: u32,
    w: usize,
    height: i32,
    dpitch: u32,
    spitch: u32,
    pattern: u32,
    copy: bool,
) {
    let mem = &mut ctx.memory.bytes;
    // 32-bit guest addresses, as run_native's: a negative pitch wraps within them.
    let (mut d32, mut s32) = (dst, src);
    let pat = pattern.to_le_bytes();
    for _ in 0..height {
        let (d, s) = (runtime::fold(d32) as usize, runtime::fold(s32) as usize);
        if copy {
            // Dword by dword, front to back (what the row code does, overlap included).
            for i in (0..w).step_by(4) {
                let v: [u8; 4] = mem[s + i..][..4].try_into().unwrap();
                mem[d + i..][..4].copy_from_slice(&v);
            }
        } else {
            for i in (0..w).step_by(4) {
                mem[d + i..][..4].copy_from_slice(&pat);
            }
        }
        d32 = d32.wrapping_add(dpitch);
        s32 = s32.wrapping_add(spitch);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::context;

    /// A negative pitch (a bottom-up bitmap: each row's address below the last) is a 32-bit
    /// wrap: the rows go up through guest memory instead of indexing 4 GB past it on a 64-bit
    /// host.
    #[test]
    fn negative_pitch_rows_go_up() {
        let mut ctx = context();
        let (src, dst) = (0x2000u32, 0x3100u32);
        for i in 0..8 {
            ctx.memory.write::<u8>(src + i, i as u8 + 1);
        }
        // Two rows of 4: the source's are consecutive, the destination's 0x100 bytes apart,
        // going up.
        let p = Params {
            width: 4,
            height: 2,
            dst_advance: (-0x104i32) as u32,
            src_advance: 0,
            dst,
            src,
            ebp: 0,
            ecx: 0,
            edx: 0,
            ebx: 0,
        };
        run_native(&mut ctx, Kind::Copy, &p);
        assert_eq!(ctx.memory[dst..][..4], [1, 2, 3, 4]);
        assert_eq!(ctx.memory[dst - 0x100..][..4], [5, 6, 7, 8]);

        // SBltROP3's rows: the same, by its pitch arguments.
        let dst = 0x5100u32;
        sblt_rows(&mut ctx, dst, src, 4, 2, (-0x100i32) as u32, 4, 0, true);
        assert_eq!(ctx.memory[dst..][..4], [1, 2, 3, 4]);
        assert_eq!(ctx.memory[dst - 0x100..][..4], [5, 6, 7, 8]);
    }
}
