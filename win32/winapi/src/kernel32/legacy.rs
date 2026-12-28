//! kernel32 functions statically linked MFC and Win32 console code reach while starting up
//! (Prey's engine, whose id Tech 4 tools link MFC statically): local and global memory sizes
//! and reallocation, global atoms, private profile strings (no .ini files: the defaults), the
//! console the engine opens for its log, process quotas, and a few string helpers.
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

use crate::Ptr;

// ---- Local and global memory (hlocal.rs: fixed blocks are pointers, moveable ones handles)

/// LocalReAlloc: LMEM_MODIFY changes only a moveable block's flags (LMEM_DISCARDABLE) and keeps
/// the handle; LMEM_DISCARDABLE without it is ERROR_INVALID_PARAMETER; a fixed block or a locked
/// moveable one stays in place unless LMEM_MOVEABLE is given; size 0 discards an unlocked
/// moveable block with LMEM_MOVEABLE; hMem 0 is ERROR_INVALID_HANDLE (issue 1133).
// Wine: dlls/kernelbase/memory.c LocalReAlloc
#[win32_derive::dllexport(nolock)]
pub fn LocalReAlloc(ctx: &mut Context, hMem: u32, #[size_t] uBytes: u32, uFlags: u32) -> u32 {
    super::hlocal::local_realloc(ctx, hMem, uBytes, uFlags)
}

/// GlobalSize: a block's size (a moveable handle's block; 0 when discarded); a freed block or
/// anything else is 0 with ERROR_INVALID_HANDLE (issue 1409).
// Wine: dlls/kernel32/heap.c GlobalSize -> LocalSize
#[win32_derive::dllexport(nolock)]
pub fn GlobalSize(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::local_size(ctx, hMem)
}

// Wine: dlls/kernel32/heap.c LocalSize
#[win32_derive::dllexport(nolock)]
pub fn LocalSize(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::local_size(ctx, hMem)
}

/// GlobalFlags: 0 for a fixed block; a moveable one's lock count with GMEM_DISCARDABLE,
/// GMEM_DISCARDED and GMEM_DDESHARE; GMEM_INVALID_HANDLE otherwise.
// Wine: dlls/kernel32/heap.c GlobalFlags
#[win32_derive::dllexport(nolock)]
pub fn GlobalFlags(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::global_flags(ctx, hMem)
}

// Wine: dlls/kernel32/heap.c LocalFlags
#[win32_derive::dllexport(nolock)]
pub fn LocalFlags(ctx: &mut Context, hMem: u32) -> u32 {
    super::hlocal::local_flags(ctx, hMem)
}

// Wine: dlls/kernel32/heap.c LocalHandle
#[win32_derive::dllexport(nolock)]
pub fn LocalHandle(ctx: &mut Context, pMem: u32) -> u32 {
    super::hlocal::local_handle(ctx, pMem)
}

// ---- The console window id Tech 4 opens for its log: output goes to the log.

// GetConsoleCP: console_cp.rs.

/// WriteConsoleA: the text (code page 437, the console's output code page) written into the
/// screen buffer at its cursor (console_wine::write_console), and to the host's stdout on an
/// inherited console's own screen buffer (console_echo.rs; else logged); the count written is
/// all of it. A handle that isn't a screen buffer (or no console) is FALSE with
/// ERROR_INVALID_HANDLE and *written 0 (C runtimes then use WriteFile).
// provenance: wine-informed dlls/kernelbase/console.c WriteConsoleA
// Wine: dlls/kernelbase/console.c WriteConsoleA (MultiByteToWideChar(GetConsoleOutputCP()),
// WriteConsoleW: *written = ret ? length : 0)
#[win32_derive::dllexport]
pub fn WriteConsoleA(
    ctx: &mut Context,
    hConsoleOutput: u32,
    lpBuffer: u32,
    nNumberOfCharsToWrite: u32,
    lpNumberOfCharsWritten: u32,
    _lpReserved: u32,
) -> bool {
    let Some(bytes) = crate::guest::bytes(&ctx.memory, lpBuffer, nNumberOfCharsToWrite as usize)
        .map(<[u8]>::to_vec)
    else {
        super::set_last_error(998); // ERROR_NOACCESS
        return false;
    };
    let ok = super::console::write_console_a(ctx, hConsoleOutput, &bytes);
    // On an inherited console's own screen buffer the text goes to the host's stdout
    // (console_echo.rs), with no log line between its pieces; elsewhere to the log.
    if !(ok && super::console_echo::echo(hConsoleOutput, &bytes)) {
        let shown: String = bytes.iter().take(1 << 16).map(|&b| b as char).collect();
        log::info!("console: {}", shown.trim_end());
    }
    if lpNumberOfCharsWritten != 0 {
        let n = if ok { nNumberOfCharsToWrite } else { 0 };
        ctx.memory.write::<u32>(lpNumberOfCharsWritten, n);
    }
    ok
}

// ---- Process quotas: accepted, without effect.

#[win32_derive::dllexport]
pub fn SetProcessWorkingSetSize(
    _ctx: &mut Context,
    _hProcess: u32,
    _dwMinimumWorkingSetSize: u32,
    _dwMaximumWorkingSetSize: u32,
) -> bool {
    // There is no working set to size; succeeding without the work is a difference, reported
    // (issue 1134).
    crate::faked::faked!(
        kind: "differs",
        "kernel32",
        "SetProcessWorkingSetSize: accepted without effect (no working set here)"
    );
    true
}

// provenance: wine-informed dlls/ntdll/unix/process.c NtSetInformationProcess
#[win32_derive::dllexport]
pub fn SetProcessAffinityMask(
    _ctx: &mut Context,
    _hProcess: u32,
    dwProcessAffinityMask: u32,
) -> bool {
    // Wine: dlls/ntdll/unix/process.c NtSetInformationProcess(ProcessAffinityMask): 0, or a
    // processor outside the system's mask (here one processor, mask 1), is
    // ERROR_INVALID_PARAMETER; mask 1 is the only one to set, and is already set.
    if dwProcessAffinityMask == 0 || dwProcessAffinityMask & !1 != 0 {
        super::set_last_error(87); // ERROR_INVALID_PARAMETER
        return false;
    }
    true
}

// ---- Strings and locales.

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

// Wine: dlls/kernelbase/locale.c GetStringTypeExW
#[win32_derive::dllexport]
pub fn GetStringTypeExW(
    ctx: &mut Context,
    _Locale: u32,
    dwInfoType: u32,
    lpSrcStr: Ptr<u16>,
    cchSrc: i32,
    lpCharType: Ptr<u16>,
) -> bool {
    super::GetStringTypeW(ctx, dwInfoType, lpSrcStr, cchSrc, lpCharType)
}

/// ConvertDefaultLocale. Wine: dlls/kernelbase/locale.c ConvertDefaultLocale
/// (NlsValidateLocale): LOCALE_NEUTRAL, LOCALE_USER_DEFAULT, LOCALE_SYSTEM_DEFAULT,
/// LOCALE_CUSTOM_DEFAULT and LOCALE_CUSTOM_UNSPECIFIED are the user's (system's) default
/// locale, US English here, and a neutral language is its default sublanguage (locale.c 4342;
/// recorded under Wine 12: 0x07 is de-DE's data). Only the carried locales' languages (German,
/// English) are mapped (locale.rs); other locales are returned as they are.
// provenance: wine-informed dlls/kernelbase/locale.c ConvertDefaultLocale
#[win32_derive::dllexport]
pub fn ConvertDefaultLocale(_ctx: &mut Context, Locale: u32) -> u32 {
    match Locale {
        0 | 0x400 | 0x800 | 0xc00 | 0x1000 => super::locale::LCID_DEFAULT,
        l if l & 0xfc00 == 0 && l != 0x7f => {
            match super::locale::carried()
                .iter()
                .find(|c| c.lcid & 0x3ff == l)
            {
                Some(c) => c.lcid,
                None => {
                    crate::faked::faked!(
                        "kernel32",
                        "ConvertDefaultLocale: a neutral language other than the carried locales' (German, English, Hindi, Japanese, Georgian, Russian, Chinese) isn't mapped to its default sublanguage"
                    );
                    l
                }
            }
        }
        l => l,
    }
}

/// EnumResourceLanguagesA: calls `lpEnumFunc(module, lpType, lpName, language, lParam)` for
/// each language of the resource, in directory order, until one returns FALSE; the result is
/// the last call's. No such type is ERROR_RESOURCE_TYPE_NOT_FOUND, no such name
/// ERROR_RESOURCE_NAME_NOT_FOUND (FALSE, no call). A NULL module is the exe; "#123" names id 123.
// Wine: dlls/kernelbase/loader.c EnumResourceLanguagesExA/ExW (get_res_nameW, the ret of the
// last callback, SetLastError of LdrFindResourceDirectory_U's status)
#[win32_derive::dllexport]
pub fn EnumResourceLanguagesA(
    ctx: &mut Context,
    hModule: u32,
    lpType: u32,
    lpName: u32,
    lpEnumFunc: u32,
    lParam: u32,
) -> u32 {
    let module = if hModule == 0 {
        super::lock().image_base
    } else {
        hModule
    };
    let type_units = res_name_units(ctx, lpType);
    let name_units = res_name_units(ctx, lpName);
    let langs = {
        let state = super::lock();
        state.resource_languages_in(
            ctx,
            module,
            res_name(lpType, &type_units),
            res_name(lpName, &name_units),
        )
    };
    let langs = match langs {
        Ok(l) => l,
        Err(code) => {
            super::set_last_error(code);
            return 0;
        }
    };
    let mut ret = 0;
    for lang in langs {
        let f = ctx.indirect32(lpEnumFunc);
        ret = ctx.call_guest(f, &[module, lpType, lpName, lang, lParam]);
        if ret == 0 {
            break;
        }
    }
    ret
}

/// EnumResourceLanguagesW: UTF-16 counterpart of EnumResourceLanguagesA.
// Wine: dlls/kernelbase/loader.c EnumResourceLanguagesExW
#[win32_derive::dllexport]
pub fn EnumResourceLanguagesW(
    ctx: &mut Context,
    hModule: u32,
    lpType: u32,
    lpName: u32,
    lpEnumFunc: u32,
    lParam: u32,
) -> u32 {
    let module = if hModule == 0 {
        super::lock().image_base
    } else {
        hModule
    };
    let type_units = res_name_units_w(ctx, lpType);
    let name_units = res_name_units_w(ctx, lpName);
    let langs = {
        let state = super::lock();
        state.resource_languages_in(
            ctx,
            module,
            res_name(lpType, &type_units),
            res_name(lpName, &name_units),
        )
    };
    let langs = match langs {
        Ok(l) => l,
        Err(code) => {
            super::set_last_error(code);
            return 0;
        }
    };
    let mut ret = 0;
    for lang in langs {
        let f = ctx.indirect32(lpEnumFunc);
        ret = ctx.call_guest(f, &[module, lpType, lpName, lang, lParam]);
        if ret == 0 {
            break;
        }
    }
    ret
}

/// A resource type or name argument's text (UTF-16), empty for an id (MAKEINTRESOURCE).
fn res_name_units_w(ctx: &Context, arg: u32) -> Vec<u16> {
    let mut units = Vec::new();
    if arg >> 16 == 0 {
        return units;
    }
    let mut at = arg;
    while let Some(pair) = crate::guest::bytes(&ctx.memory, at, 2) {
        let Ok(bytes) = <[u8; 2]>::try_from(pair) else {
            break;
        };
        let u = u16::from_le_bytes(bytes);
        if u == 0 {
            break;
        }
        units.push(u);
        at = at.wrapping_add(2);
    }
    units
}

/// A resource type or name argument's text (UTF-16, from the ANSI code page), empty for an id
/// (MAKEINTRESOURCE).
fn res_name_units(ctx: &Context, arg: u32) -> Vec<u16> {
    let mut units = Vec::new();
    if arg >> 16 == 0 {
        return units;
    }
    let mut at = arg;
    while let Some(&b) = crate::guest::bytes(&ctx.memory, at, 1).and_then(|s| s.first()) {
        if b == 0 {
            break;
        }
        units.push(super::nls::cp1252_to_unicode(b));
        at = at.wrapping_add(1);
    }
    units
}

/// A resource type or name argument: an id, "#<number>" as that id, else the name.
// Wine: dlls/kernelbase/loader.c get_res_nameW: "#" then RtlUnicodeStringToInteger base 10
// (leading characters up to ' ' skipped, one sign, digits up to the first non-digit: "#abc" is
// id 0); a failure or a value above 0xFFFF is STATUS_INVALID_PARAMETER, ERROR_INVALID_PARAMETER.
fn res_name(arg: u32, units: &[u16]) -> Result<exe::ResourceName<'_>, u32> {
    if arg >> 16 == 0 {
        return Ok(exe::ResourceName::Id(arg));
    }
    let Some(rest) = units.strip_prefix(&[u16::from(b'#')]) else {
        return Ok(exe::ResourceName::Name(widestring::U16Str::from_slice(
            units,
        )));
    };
    let mut s = rest;
    while let Some((&c, tail)) = s.split_first()
        && c <= u16::from(b' ')
    {
        s = tail;
    }
    let mut minus = false;
    if let Some((&c, tail)) = s.split_first()
        && (c == u16::from(b'+') || c == u16::from(b'-'))
    {
        minus = c == u16::from(b'-');
        s = tail;
    }
    let mut value: u32 = 0;
    for &c in s {
        let Some(d) = char::from_u32(u32::from(c)).and_then(|c| c.to_digit(10)) else {
            break;
        };
        value = value.wrapping_mul(10).wrapping_add(d);
    }
    if minus {
        value = value.wrapping_neg();
    }
    if value >> 16 != 0 {
        return Err(87); // ERROR_INVALID_PARAMETER
    }
    Ok(exe::ResourceName::Id(value))
}

#[cfg(test)]
mod edge_tests {
    use super::*;
    use crate::kernel32::{GlobalAddAtomA, GlobalDeleteAtom, GlobalFindAtomA, GlobalGetAtomNameA};
    use crate::test_util::{context, in_own_process};

    /// Atoms at their edges, as Wine's: a MAKEINTATOM pointer of 0xC000 or more, an empty name
    /// or a name too long are refused; atom numbers not in the table, a buffer of size 0 or
    /// outside guest memory, a name that doesn't fit, a full table: errors (0), never a panic.
    /// Names match case-insensitively and keep their first case.
    #[test]
    fn atoms_out_of_range() {
        in_own_process(concat!(module_path!(), "::atoms_out_of_range"), || {
            let mut ctx = context();
            // Strings need a non-zero high word (a lower pointer is an integral atom).
            ctx.memory = runtime::Memory::leak_new(0x2_0000);
            ctx.memory.null_page = false;
            let end = ctx.memory.bytes.len() as u32;
            let s = 0x1_0000;
            let put = |ctx: &mut Context, name: &[u8]| {
                assert!(crate::guest::write_bytes(&mut ctx.memory, s, name));
            };
            put(&mut ctx, b"Abc\0");
            let a = GlobalAddAtomA(&mut ctx, s);
            assert_eq!(a, 0xc000);
            put(&mut ctx, b"aBC\0");
            assert_eq!(GlobalFindAtomA(&mut ctx, s), a);
            assert_eq!(GlobalAddAtomA(&mut ctx, 0xc123), 0);
            assert_eq!(GlobalAddAtomA(&mut ctx, 0x1234), 0x1234);
            put(&mut ctx, b"\0");
            assert_eq!(GlobalAddAtomA(&mut ctx, s), 0);
            let long = [b'x'; 300];
            put(&mut ctx, &long);
            ctx.memory.write::<u8>(s + 300, 0);
            assert_eq!(GlobalAddAtomA(&mut ctx, s), 0);
            for atom in [0xffff, 0xc001] {
                assert_eq!(GlobalDeleteAtom(&mut ctx, atom), atom);
            }
            assert_eq!(GlobalDeleteAtom(&mut ctx, 0xbfff), 0);
            // provenance: clean (Wine 12.0-rc1 run, deusex-web tools/wine_oracle/kernel32_oracle.c)
            // A string atom added twice takes two deletes, each answering 0 (Wine 12.0-rc1:
            // deusex-web tools/wine_oracle/kernel32_oracle.c). Found by: mutation.
            put(&mut ctx, b"Twice\0");
            let t = GlobalAddAtomA(&mut ctx, s);
            assert_eq!(GlobalAddAtomA(&mut ctx, s), t);
            assert_eq!(GlobalDeleteAtom(&mut ctx, t), 0);
            assert_eq!(GlobalFindAtomA(&mut ctx, s), t);
            assert_eq!(GlobalDeleteAtom(&mut ctx, t), 0);
            assert_eq!(GlobalFindAtomA(&mut ctx, s), 0);
            assert_eq!(GlobalDeleteAtom(&mut ctx, t), t);
            assert_eq!(GlobalDeleteAtom(&mut ctx, 0x1234), 0);
            for (buf, size) in [(0x3000, 0), (0x3000, -5), (end - 2, 16), (u32::MAX, 16)] {
                assert_eq!(
                    GlobalGetAtomNameA(&mut ctx, a, buf, size),
                    0,
                    "{buf:#x} {size}"
                );
            }
            assert_eq!(GlobalGetAtomNameA(&mut ctx, a, 0x3000, 3), 0, "cut short");
            assert_eq!(ctx.memory.read::<[u8; 3]>(0x3000), *b"Ab\0");
            assert_eq!(GlobalGetAtomNameA(&mut ctx, a, 0x3000, 4), 3);
            assert_eq!(ctx.memory.read::<[u8; 4]>(0x3000), *b"Abc\0");
            assert_eq!(GlobalGetAtomNameA(&mut ctx, 0xffff, 0x3000, 16), 0);
            // Wine's is_integral_atom (dlls/ntdll/unix/sync.c): "#<digits>" is integral, its
            // number taken mod 0x10000; 0 and 0xC000 up are ERROR_INVALID_PARAMETER; "#",
            // "#+5" and "#12a" are string names. An empty name is ERROR_INVALID_PARAMETER for
            // GlobalFindAtomA too (atom.c: no characters converted).
            for (name, want, err) in [
                (&b"#1234\0"[..], 1234u16, None),
                (b"#70000\0", 4464, None),
                (b"#0\0", 0, Some(87)),
                (b"#49152\0", 0, Some(87)),
            ] {
                put(&mut ctx, name);
                super::super::set_last_error(0xdeadbeef);
                assert_eq!(GlobalAddAtomA(&mut ctx, s), want, "{name:?}");
                assert_eq!(GlobalFindAtomA(&mut ctx, s), want, "{name:?}");
                assert_eq!(
                    super::super::last_error(),
                    err.unwrap_or(0xdeadbeef),
                    "{name:?}"
                );
            }
            for name in [&b"#\0"[..], b"#+5\0", b"#12a\0"] {
                put(&mut ctx, name);
                let atom = GlobalAddAtomA(&mut ctx, s);
                assert!(atom >= 0xc000, "{name:?} is a string atom");
                assert_eq!(GlobalDeleteAtom(&mut ctx, atom), 0);
            }
            put(&mut ctx, b"\0");
            super::super::set_last_error(0xdeadbeef);
            assert_eq!(GlobalFindAtomA(&mut ctx, s), 0);
            assert_eq!(super::super::last_error(), 87);

            // A full table: 0x4000 string atoms, then none.
            for i in 1..0x4000 {
                put(&mut ctx, format!("n{i}\0").as_bytes());
                assert_ne!(GlobalAddAtomA(&mut ctx, s), 0, "{i}");
            }
            put(&mut ctx, b"full\0");
            assert_eq!(GlobalAddAtomA(&mut ctx, s), 0);
        });
    }

    /// WriteConsoleA of a buffer past the guest memory fails instead of panicking; lstrcmpW
    /// of a string running to 4 GB stops there.
    #[test]
    fn console_and_strings_out_of_range() {
        let mut ctx = context();
        let end = ctx.memory.bytes.len() as u32;
        assert!(!WriteConsoleA(&mut ctx, 0, end - 4, 100, 0, 0));
        // In range, but 0 isn't a console handle: FALSE (Wine: kernelbase console.c console_ioctl,
        // any failed ioctl is STATUS_INVALID_HANDLE).
        assert!(!WriteConsoleA(&mut ctx, 0, 0x2000, 4, 0, 0));
        ctx.memory.write::<u16>(0x2000, 0);
        let _ = crate::kernel32::lstrcmpW(&mut ctx, Ptr::new(0x2000), Ptr::new(0x2000));
    }
}
