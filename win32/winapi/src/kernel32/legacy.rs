//! kernel32 functions statically linked MFC and Win32 console code reach while starting up
//! (Prey's engine, whose id Tech 4 tools link MFC statically): local and global memory sizes
//! and reallocation, global atoms, private profile strings (no .ini files: the defaults), the
//! console the engine opens for its log, process quotas, and a few string helpers.

use runtime::Context;

use super::lock;
use crate::Ptr;

// ---- Local and global memory (fixed: handle = pointer, as GlobalAlloc/LocalAlloc hand out)

const LMEM_ZEROINIT: u32 = 0x40;
const LMEM_MODIFY: u32 = 0x80;

/// LocalReAlloc: LMEM_MODIFY only changes flags (of fixed memory: nothing); otherwise the block
/// moves as HeapReAlloc's would.
#[win32_derive::dllexport]
pub fn LocalReAlloc(ctx: &mut Context, hMem: u32, uBytes: u32, uFlags: u32) -> u32 {
    if uFlags & LMEM_MODIFY != 0 {
        return hMem;
    }
    if hMem == 0 {
        return 0;
    }
    let flags = if uFlags & LMEM_ZEROINIT != 0 {
        super::GMEM::ZEROINIT
    } else {
        super::GMEM::empty()
    };
    super::GlobalReAlloc(ctx, hMem, uBytes, flags)
}

#[win32_derive::dllexport]
pub fn GlobalSize(ctx: &mut Context, hMem: u32) -> u32 {
    if hMem == 0 {
        return 0;
    }
    lock().process_heap.size(&mut ctx.memory, hMem)
}

/// GlobalFlags: fixed, unlocked, not discarded.
#[win32_derive::dllexport]
pub fn GlobalFlags(_ctx: &mut Context, _hMem: u32) -> u32 {
    0
}

// ---- Global atoms: strings by 16-bit numbers from 0xC000, case-insensitive.

struct Atoms {
    names: Vec<(String, u32)>,
}

static ATOMS: std::sync::Mutex<Atoms> = std::sync::Mutex::new(Atoms { names: Vec::new() });

/// An integer atom ("#123" or a value below 0xC000 passed as the pointer).
fn int_atom(ctx: &Context, p: u32) -> Option<u16> {
    if p < 0xc000 {
        return Some(p as u16);
    }
    let s = ctx.memory.read_str(p);
    s.strip_prefix('#').and_then(|n| n.parse().ok())
}

#[win32_derive::dllexport]
pub fn GlobalAddAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if let Some(a) = int_atom(ctx, lpString) {
        return a;
    }
    let s = ctx.memory.read_str(lpString).to_ascii_lowercase();
    let mut t = ATOMS.lock().unwrap();
    if let Some(i) = t.names.iter().position(|n| n.0 == s) {
        t.names[i].1 += 1;
        return 0xc000 + i as u16;
    }
    if let Some(i) = t.names.iter().position(|n| n.1 == 0) {
        t.names[i] = (s, 1);
        return 0xc000 + i as u16;
    }
    t.names.push((s, 1));
    0xc000 + t.names.len() as u16 - 1
}

#[win32_derive::dllexport]
pub fn GlobalFindAtomA(ctx: &mut Context, lpString: u32) -> u16 {
    if let Some(a) = int_atom(ctx, lpString) {
        return a;
    }
    let s = ctx.memory.read_str(lpString).to_ascii_lowercase();
    let t = ATOMS.lock().unwrap();
    t.names
        .iter()
        .position(|n| n.0 == s && n.1 > 0)
        .map_or(0, |i| 0xc000 + i as u16)
}

#[win32_derive::dllexport]
pub fn GlobalDeleteAtom(_ctx: &mut Context, nAtom: u16) -> u16 {
    if nAtom >= 0xc000 {
        let mut t = ATOMS.lock().unwrap();
        if let Some(n) = t.names.get_mut((nAtom - 0xc000) as usize) {
            n.1 = n.1.saturating_sub(1);
        }
    }
    0
}

#[win32_derive::dllexport]
pub fn GlobalGetAtomNameA(ctx: &mut Context, nAtom: u16, lpBuffer: u32, nSize: i32) -> u32 {
    let name = if nAtom < 0xc000 {
        format!("#{nAtom}")
    } else {
        let t = ATOMS.lock().unwrap();
        match t.names.get((nAtom - 0xc000) as usize) {
            Some(n) if n.1 > 0 => n.0.clone(),
            _ => return 0,
        }
    };
    if nSize <= 0 {
        return 0;
    }
    let n = name.len().min(nSize as usize - 1);
    ctx.memory[lpBuffer..][..n].copy_from_slice(&name.as_bytes()[..n]);
    ctx.memory.write::<u8>(lpBuffer + n as u32, 0);
    n as u32
}

// ---- Private profiles: no .ini files exist; reads return the defaults, writes succeed.

#[win32_derive::dllexport]
pub fn GetPrivateProfileIntA(
    _ctx: &mut Context,
    _lpAppName: u32,
    _lpKeyName: u32,
    nDefault: i32,
    _lpFileName: u32,
) -> i32 {
    nDefault
}

#[win32_derive::dllexport]
pub fn GetPrivateProfileStringA(
    ctx: &mut Context,
    _lpAppName: u32,
    _lpKeyName: u32,
    lpDefault: u32,
    lpReturnedString: u32,
    nSize: u32,
    _lpFileName: u32,
) -> u32 {
    if nSize == 0 || lpReturnedString == 0 {
        return 0;
    }
    let d = if lpDefault == 0 {
        String::new()
    } else {
        ctx.memory.read_str(lpDefault)
    };
    let d = d.trim_end();
    let n = d.len().min(nSize as usize - 1);
    ctx.memory[lpReturnedString..][..n].copy_from_slice(&d.as_bytes()[..n]);
    ctx.memory.write::<u8>(lpReturnedString + n as u32, 0);
    n as u32
}

#[win32_derive::dllexport]
pub fn WritePrivateProfileStringA(
    _ctx: &mut Context,
    _lpAppName: u32,
    _lpKeyName: u32,
    _lpString: u32,
    _lpFileName: u32,
) -> bool {
    true
}

// ---- The console window id Tech 4 opens for its log: output goes to the log.

#[win32_derive::dllexport]
pub fn GetConsoleCP(_ctx: &mut Context) -> u32 {
    437
}

#[win32_derive::dllexport]
pub fn WriteConsoleA(
    ctx: &mut Context,
    _hConsoleOutput: u32,
    lpBuffer: u32,
    nNumberOfCharsToWrite: u32,
    lpNumberOfCharsWritten: u32,
    _lpReserved: u32,
) -> bool {
    let n = nNumberOfCharsToWrite.min(1 << 16) as usize;
    let text = String::from_utf8_lossy(&ctx.memory[lpBuffer..][..n]).into_owned();
    log::info!("console: {}", text.trim_end());
    if lpNumberOfCharsWritten != 0 {
        ctx.memory
            .write::<u32>(lpNumberOfCharsWritten, nNumberOfCharsToWrite);
    }
    true
}

// ---- Process quotas: accepted, without effect.

#[win32_derive::dllexport]
pub fn SetProcessWorkingSetSize(
    _ctx: &mut Context,
    _hProcess: u32,
    _dwMinimumWorkingSetSize: u32,
    _dwMaximumWorkingSetSize: u32,
) -> bool {
    true
}

#[win32_derive::dllexport]
pub fn SetProcessAffinityMask(
    _ctx: &mut Context,
    _hProcess: u32,
    _dwProcessAffinityMask: u32,
) -> bool {
    true
}

// ---- Strings and locales.

/// lstrcmpA: case-sensitive, as -1, 0 or 1 (byte order; the word sort of CompareString is not
/// modelled).
#[win32_derive::dllexport]
pub fn lstrcmpA(ctx: &mut Context, lpString1: Ptr<u8>, lpString2: Ptr<u8>) -> i32 {
    let a = ctx.memory.read_cstr(lpString1.addr);
    let b = ctx.memory.read_cstr(lpString2.addr);
    a.cmp(&b) as i32
}

#[win32_derive::dllexport]
pub fn lstrcmpW(ctx: &mut Context, lpString1: Ptr<u16>, lpString2: Ptr<u16>) -> i32 {
    let read = |p: u32| {
        (0..)
            .map(|i| ctx.memory.read::<u16>(p + 2 * i))
            .take_while(|&c| c != 0)
            .collect::<Vec<u16>>()
    };
    read(lpString1.addr).cmp(&read(lpString2.addr)) as i32
}

#[win32_derive::dllexport]
pub fn GetStringTypeExA(
    ctx: &mut Context,
    Locale: u32,
    dwInfoType: u32,
    lpSrcStr: Ptr<u8>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    super::GetStringTypeA(ctx, Locale, dwInfoType, lpSrcStr, cchSrc, lpCharType)
}

/// ConvertDefaultLocale: the neutral and default locales are US English.
#[win32_derive::dllexport]
pub fn ConvertDefaultLocale(_ctx: &mut Context, Locale: u32) -> u32 {
    match Locale {
        0 | 0x400 | 0x800 => 0x409,
        l => l,
    }
}

#[win32_derive::dllexport]
pub fn EnumResourceLanguagesA(
    _ctx: &mut Context,
    a0: u32,
    a1: u32,
    a2: u32,
    a3: u32,
    a4: u32,
) -> u32 {
    crate::unimplemented_call!(
        "kernel32!EnumResourceLanguagesA",
        0x0u32,
        a0,
        a1,
        a2,
        a3,
        a4
    )
}

#[win32_derive::dllexport]
pub fn OpenFile(_ctx: &mut Context, a0: u32, a1: u32, a2: u32) -> u32 {
    crate::unimplemented_call!("kernel32!OpenFile", 0xffffffffu32, a0, a1, a2)
}

#[win32_derive::dllexport]
pub fn WinExec(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("kernel32!WinExec", 0x0u32, a0, a1)
}
