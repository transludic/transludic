// SPDX-License-Identifier: Apache-2.0 AND LGPL-2.1-or-later
// hex2bin, parse_uuid follow Wine (found by the provenance review, issue 628 follow-up); the rest
// is this project's. See NOTICE and doc/LICENSING.md.
// Wine 12.0-rc1 dlls/rpcrt4/rpcrt4_main.c:
//   Copyright 2000 Huw D M Davies for CodeWeavers
// The parts derived from Wine (marked `provenance:` beside them) are under the GNU Lesser
// General Public License, version 2.1 or (at your option) any later version, as Wine is
// (LICENSES/LGPL-2.1-or-later.txt); the rest is Apache-2.0 (LICENSE).
//! rpcrt4.dll: the UUID helpers games import (UuidCreate for session ids, the string forms for
//! saving them), each as Wine's rpcrt4_main.c. No RPC transport: the binding and NDR functions
//! aren't here (no catalog title imports one).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use runtime::Context;

const RPC_S_OK: u32 = 0;
const RPC_S_OUT_OF_MEMORY: u32 = 14; // ERROR_OUTOFMEMORY
const RPC_S_INVALID_STRING_UUID: u32 = 1705;

/// A UUID's 16 bytes as Windows lays it out (Data1 u32, Data2 u16, Data3 u16 little-endian,
/// Data4 8 bytes); NULL or memory that isn't the guest's reads as the nil UUID, as Wine's
/// `if (!Uuid) Uuid = &uuid_nil`.
fn read_uuid(ctx: &Context, addr: u32) -> [u8; 16] {
    if addr == 0 {
        return [0; 16];
    }
    crate::guest::bytes(&ctx.memory, addr, 16)
        .and_then(|b| <[u8; 16]>::try_from(b).ok())
        .unwrap_or([0; 16])
}

/// Wine's UUID text: "%08lx-%04x-%04x-%02x%02x-%02x%02x%02x%02x%02x%02x", lower case.
fn uuid_text(u: &[u8; 16]) -> String {
    let d1 = u32::from_le_bytes([u[0], u[1], u[2], u[3]]);
    let d2 = u16::from_le_bytes([u[4], u[5]]);
    let d3 = u16::from_le_bytes([u[6], u[7]]);
    let mut s = format!("{d1:08x}-{d2:04x}-{d3:04x}-{:02x}{:02x}-", u[8], u[9]);
    for b in &u[10..] {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

// provenance: wine-port dlls/rpcrt4/rpcrt4_main.c hex2bin[] (lines 582-591) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// Wine's hex2bin table: a digit's value, 0 for anything else (so '0' and a non-digit look
/// the same, which the callers tell apart by comparing with '0').
fn hex2bin(c: u32) -> u8 {
    let v = match c {
        0x30..=0x39 => c.wrapping_sub(0x30),
        0x41..=0x46 => c.wrapping_sub(0x41 - 10),
        0x61..=0x66 => c.wrapping_sub(0x61 - 10),
        _ => 0,
    };
    v as u8
}

/// The text form's byte order (Data1 and Data2, Data3 big-endian in the text) to the UUID's
/// memory order (little-endian fields, then Data4 as is).
const TEXT_TO_UUID: [usize; 16] = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];

// provenance: wine-port dlls/rpcrt4/rpcrt4_main.c UuidFromStringA (lines 596-630) (LGPL-2.1-or-later) (borderline: see plans/PROVENANCE_INVENTORY.md)
/// UuidFromString's parse of 36 characters (A or W), as Wine: dashes at 8, 13, 18, 23, every
/// other character a hex digit (`s[i] > 'f' || (!hex2bin[s[i]] && s[i] != '0')` rejects).
fn parse_uuid(s: &[u32]) -> Option<[u8; 16]> {
    if s.len() != 36 {
        return None;
    }
    let mut nibbles = Vec::with_capacity(32);
    for (i, &c) in s.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if c != u32::from(b'-') {
                return None;
            }
            continue;
        }
        if c > u32::from(b'f') || (hex2bin(c) == 0 && c != u32::from(b'0')) {
            return None;
        }
        nibbles.push(hex2bin(c));
    }
    // The 16 bytes in text order, then in memory order.
    let text: Vec<u8> = nibbles
        .chunks_exact(2)
        .map(|p| match *p {
            [hi, lo] => hi.wrapping_shl(4) | lo,
            _ => 0,
        })
        .collect();
    Some(TEXT_TO_UUID.map(|i| text.get(i).copied().unwrap_or(0)))
}

/// Write a parsed UUID (or the nil one) to `uuid`; RPC_S_OK.
fn store(ctx: &mut Context, uuid: u32, u: &[u8; 16]) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, uuid, u);
    RPC_S_OK
}

/// UuidCreate: an RFC 4122 version 4 UUID (random, version nibble 4, variant bits 10).
// Wine: dlls/rpcrt4/rpcrt4_main.c UuidCreate (RtlGenRandom (advapi32::gen_random), then Data3 &= 0x0fff |= 0x4000,
// Data4[0] &= 0x3f |= 0x80; always RPC_S_OK)
#[win32_derive::dllexport]
pub fn UuidCreate(ctx: &mut Context, Uuid: u32) -> u32 {
    let mut u = [0u8; 16];
    // Wine ignores RtlGenRandom's result (the source doesn't fail in practice); the same here.
    crate::advapi32::gen_random(&mut u);
    // Data3 is bytes 6..8, little-endian: its top nibble is byte 7's.
    u[7] = (u[7] & 0x0f) | 0x40;
    u[8] = (u[8] & 0x3f) | 0x80;
    store(ctx, Uuid, &u)
}

/// UuidEqual: whether two UUIDs are equal (NULL is the nil UUID); *Status = RPC_S_OK.
// Wine: dlls/rpcrt4/rpcrt4_main.c UuidEqual (!UuidCompare; UuidCompare sets *Status first and
// reads NULL as uuid_nil)
#[win32_derive::dllexport]
pub fn UuidEqual(ctx: &mut Context, Uuid1: u32, Uuid2: u32, Status: u32) -> i32 {
    ctx.memory.write::<u32>(Status, RPC_S_OK);
    i32::from(read_uuid(ctx, Uuid1) == read_uuid(ctx, Uuid2))
}

/// A NUL-terminated copy of `bytes` on the process heap (rpcrt4's malloc), or 0 when full.
fn heap_copy(ctx: &mut Context, bytes: &[u8]) -> u32 {
    let Ok(len) = u32::try_from(bytes.len()) else {
        return 0;
    };
    let k = crate::kernel32::lock();
    let Some(addr) = k.process_heap.try_alloc(&mut ctx.memory, len) else {
        return 0;
    };
    if !crate::guest::write_bytes(&mut ctx.memory, addr, bytes) {
        k.process_heap.free(&mut ctx.memory, addr);
        return 0;
    }
    addr
}

/// UuidToStringA: *StringUuid = a new string of the UUID's text (NULL: the nil UUID), to free
/// with RpcStringFreeA.
// Wine: dlls/rpcrt4/rpcrt4_main.c UuidToStringA (malloc(37), RPC_S_OUT_OF_MEMORY if that
// fails; lower-case hex)
#[win32_derive::dllexport]
pub fn UuidToStringA(ctx: &mut Context, Uuid: u32, StringUuid: u32) -> u32 {
    let mut text = uuid_text(&read_uuid(ctx, Uuid)).into_bytes();
    text.push(0);
    let s = heap_copy(ctx, &text);
    ctx.memory.write::<u32>(StringUuid, s);
    if s == 0 {
        return RPC_S_OUT_OF_MEMORY;
    }
    RPC_S_OK
}

/// UuidToStringW: UuidToStringA's text as UTF-16.
// Wine: dlls/rpcrt4/rpcrt4_main.c UuidToStringW (RPCRT4_strdupAtoW of the same text)
#[win32_derive::dllexport]
pub fn UuidToStringW(ctx: &mut Context, Uuid: u32, StringUuid: u32) -> u32 {
    let text = uuid_text(&read_uuid(ctx, Uuid));
    let wide: Vec<u8> = text
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    let s = heap_copy(ctx, &wide);
    ctx.memory.write::<u32>(StringUuid, s);
    if s == 0 {
        return RPC_S_OUT_OF_MEMORY;
    }
    RPC_S_OK
}

/// RpcStringFree: free *String (from UuidToString*); always RPC_S_OK. Wine doesn't clear the
/// pointer, so neither does this.
// Wine: dlls/rpcrt4/rpcrt4_main.c RpcStringFreeA (free(*String); RPC_S_OK). Wine dereferences
// a NULL String and faults; here a NULL String is ignored (no program relies on the fault).
#[win32_derive::dllexport]
pub fn RpcStringFreeA(ctx: &mut Context, String: u32) -> u32 {
    string_free(ctx, String)
}

// Wine: dlls/rpcrt4/rpcrt4_main.c RpcStringFreeW (as RpcStringFreeA)
#[win32_derive::dllexport]
pub fn RpcStringFreeW(ctx: &mut Context, String: u32) -> u32 {
    string_free(ctx, String)
}

fn string_free(ctx: &mut Context, string: u32) -> u32 {
    if string == 0 {
        return RPC_S_OK;
    }
    let s = ctx.memory.read::<u32>(string);
    if s != 0 {
        crate::kernel32::lock()
            .process_heap
            .free(&mut ctx.memory, s);
    }
    RPC_S_OK
}

/// UuidFromStringA: parse "xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx" (no braces); NULL gives the
/// nil UUID.
// Wine: dlls/rpcrt4/rpcrt4_main.c UuidFromStringA (NULL: UuidCreateNil; not 36 characters, a
// dash missing or a non-hex digit: RPC_S_INVALID_STRING_UUID, *uuid untouched)
#[win32_derive::dllexport]
pub fn UuidFromStringA(ctx: &mut Context, s: u32, uuid: u32) -> u32 {
    if s == 0 {
        return store(ctx, uuid, &[0; 16]);
    }
    let chars: Vec<u32> = ctx
        .memory
        .read_cstr(s)
        .iter()
        .map(|&b| u32::from(b))
        .collect();
    match parse_uuid(&chars) {
        Some(u) => store(ctx, uuid, &u),
        None => RPC_S_INVALID_STRING_UUID,
    }
}

/// UuidFromStringW: UuidFromStringA for UTF-16.
// Wine: dlls/rpcrt4/rpcrt4_main.c UuidFromStringW (as UuidFromStringA, lstrlenW)
#[win32_derive::dllexport]
pub fn UuidFromStringW(ctx: &mut Context, s: u32, uuid: u32) -> u32 {
    if s == 0 {
        return store(ctx, uuid, &[0; 16]);
    }
    let chars: Vec<u32> = ctx
        .memory
        .read_wstr(s)
        .into_vec()
        .into_iter()
        .map(u32::from)
        .collect();
    match parse_uuid(&chars) {
        Some(u) => store(ctx, uuid, &u),
        None => RPC_S_INVALID_STRING_UUID,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A context with a process heap (kernel32's global state: a test in its own process).
    fn ctx_with_heap() -> Context {
        let ctx = crate::test_util::context();
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
        ctx
    }

    fn put_a(ctx: &mut Context, at: u32, s: &str) -> u32 {
        let mut b = s.as_bytes().to_vec();
        b.push(0);
        crate::guest::write_bytes(&mut ctx.memory, at, &b);
        at
    }

    fn put_w(ctx: &mut Context, at: u32, s: &str) -> u32 {
        let b: Vec<u8> = s
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        crate::guest::write_bytes(&mut ctx.memory, at, &b);
        at
    }

    /// Wine's tests/rpc.c UuidCreate_test: version 4, variant 10, and two calls differ.
    #[test]
    fn uuid_create_v4() {
        let mut ctx = crate::test_util::context();
        assert_eq!(UuidCreate(&mut ctx, 0x2000), RPC_S_OK);
        assert_eq!(UuidCreate(&mut ctx, 0x2010), RPC_S_OK);
        let a = read_uuid(&ctx, 0x2000);
        let b = read_uuid(&ctx, 0x2010);
        assert_ne!(a, b);
        // A hundred more, all different.
        let mut seen = std::collections::HashSet::new();
        for _ in 0..100 {
            UuidCreate(&mut ctx, 0x2020);
            assert!(seen.insert(read_uuid(&ctx, 0x2020)), "a UUID repeated");
        }
        for u in [a, b] {
            let d3 = u16::from_le_bytes([u[6], u[7]]);
            assert_eq!(d3 >> 12, 4, "version");
            assert_eq!(u[8] & 0xc0, 0x80, "variant");
        }
    }

    /// Wine's tests/rpc.c UuidConversionAndComparison: equal to itself, not to another, NULL
    /// equals nil; *Status RPC_S_OK.
    #[test]
    fn uuid_equal() {
        let mut ctx = crate::test_util::context();
        UuidCreate(&mut ctx, 0x2000);
        UuidCreate(&mut ctx, 0x2010);
        ctx.memory.write::<u32>(0x2100, 0xdead);
        assert_eq!(UuidEqual(&mut ctx, 0x2000, 0x2000, 0x2100), 1);
        assert_eq!(ctx.memory.read::<u32>(0x2100), RPC_S_OK);
        assert_eq!(UuidEqual(&mut ctx, 0x2000, 0x2010, 0x2100), 0);
        crate::guest::write_bytes(&mut ctx.memory, 0x2020, &[0; 16]);
        assert_eq!(UuidEqual(&mut ctx, 0, 0x2020, 0x2100), 1);
        assert_eq!(UuidEqual(&mut ctx, 0, 0x2000, 0x2100), 0);
    }

    /// UuidToString then UuidFromString round trip (A and W), lower-case text as Wine, and the
    /// string freed with RpcStringFree.
    #[test]
    fn uuid_string_round_trip() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::uuid_string_round_trip"),
            uuid_string_round_trip_body,
        );
    }

    fn uuid_string_round_trip_body() {
        let mut ctx = ctx_with_heap();
        let text = "6ba7b810-9dad-11d1-80b4-00c04fd430c8";
        assert_eq!(
            {
                let p = put_a(&mut ctx, 0x3000, text);
                UuidFromStringA(&mut ctx, p, 0x2000)
            },
            RPC_S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(0x2000), 0x6ba7b810);
        assert_eq!(ctx.memory.read::<u16>(0x2004), 0x9dad);
        assert_eq!(ctx.memory.read::<u16>(0x2006), 0x11d1);
        assert_eq!(
            ctx.memory.read::<[u8; 8]>(0x2008),
            [0x80, 0xb4, 0, 0xc0, 0x4f, 0xd4, 0x30, 0xc8]
        );
        assert_eq!(UuidToStringA(&mut ctx, 0x2000, 0x2100), RPC_S_OK);
        let s = ctx.memory.read::<u32>(0x2100);
        assert_ne!(s, 0);
        assert_eq!(ctx.memory.read_str(s), text);
        assert_eq!(RpcStringFreeA(&mut ctx, 0x2100), RPC_S_OK);

        // Upper case parses; W forms.
        let upper = text.to_uppercase();
        assert_eq!(
            {
                let p = put_w(&mut ctx, 0x3100, &upper);
                UuidFromStringW(&mut ctx, p, 0x2020)
            },
            RPC_S_OK
        );
        assert_eq!(read_uuid(&ctx, 0x2020), read_uuid(&ctx, 0x2000));
        assert_eq!(UuidToStringW(&mut ctx, 0x2020, 0x2104), RPC_S_OK);
        let w = ctx.memory.read::<u32>(0x2104);
        assert_eq!(ctx.memory.read_wstr(w).to_string_lossy(), text);
        assert_eq!(RpcStringFreeW(&mut ctx, 0x2104), RPC_S_OK);

        // NULL: the nil UUID both ways.
        assert_eq!(UuidToStringA(&mut ctx, 0, 0x2108), RPC_S_OK);
        let s = ctx.memory.read::<u32>(0x2108);
        assert_eq!(
            ctx.memory.read_str(s),
            "00000000-0000-0000-0000-000000000000"
        );
        ctx.memory.write::<u32>(0x2030, 0xffff_ffff);
        assert_eq!(UuidFromStringA(&mut ctx, 0, 0x2030), RPC_S_OK);
        assert_eq!(read_uuid(&ctx, 0x2030), [0; 16]);
        assert_eq!(RpcStringFreeA(&mut ctx, 0), RPC_S_OK);
    }

    /// Wine's tests/rpc.c UuidConversionAndComparison's invalid strings: braces, wrong length,
    /// a misplaced dash, a non-hex digit; *uuid untouched.
    #[test]
    fn uuid_from_string_invalid() {
        let mut ctx = crate::test_util::context();
        crate::guest::write_bytes(&mut ctx.memory, 0x2000, &[0xaa; 16]);
        for bad in [
            "{6ba7b810-9dad-11d1-80b4-00c04fd430c8}",
            "6ba7b810-9dad-11d1-80b4-00c04fd430c",
            "6ba7b8109-dad-11d1-80b4-00c04fd430c8",
            "6ba7b810-9dad-11d1-80b4-00c04fd430cg",
            "6ba7b810-9dad-11d1-80b4-00c04fd430c ",
            "",
        ] {
            assert_eq!(
                {
                    let p = put_a(&mut ctx, 0x3000, bad);
                    UuidFromStringA(&mut ctx, p, 0x2000)
                },
                RPC_S_INVALID_STRING_UUID,
                "{bad:?}"
            );
            assert_eq!(
                {
                    let p = put_w(&mut ctx, 0x3100, bad);
                    UuidFromStringW(&mut ctx, p, 0x2000)
                },
                RPC_S_INVALID_STRING_UUID,
                "{bad:?} (W)"
            );
        }
        assert_eq!(read_uuid(&ctx, 0x2000), [0xaa; 16]);
    }
}
