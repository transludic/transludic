use runtime::Context;

#[win32_derive::dllexport]
pub fn CoInitialize(_ctx: &mut Context, _pvReserved: u32) -> u32 /* HRESULT */ {
    0 // S_OK
}

#[win32_derive::dllexport]
pub fn CoUninitialize(_ctx: &mut Context) {}

/// The classes CoCreateInstance makes (iids.rs names; tc --report-imports reads this).
pub const CLASSES: &[&str] = &["CLSID_DirectSound", "CLSID_DirectSound8"];

/// The classes CoCreateInstance can make: DirectSound (also DirectSound8, whose interface
/// starts the same). Others, such as the A3D and EAX drivers that audio libraries probe for,
/// are reported as not registered.
#[win32_derive::dllexport]
pub fn CoCreateInstance(
    ctx: &mut Context,
    rclsid: u32,
    _pUnkOuter: u32,
    _dwClsContext: u32,
    _riid: u32,
    ppv: u32,
) -> u32 /* HRESULT */ {
    const CLSID_DIRECTSOUND: u128 = 0x47d4d946_62e8_11cf_93bc_444553540000;
    const CLSID_DIRECTSOUND8: u128 = 0x3901cc3f_84b5_4fa4_ba35_aa8172b8a09b;
    const REGDB_E_CLASSNOTREG: u32 = 0x8004_0154;
    let clsid = read_guid(ctx, rclsid);
    let obj = match clsid {
        CLSID_DIRECTSOUND | CLSID_DIRECTSOUND8 => crate::dsound::create(ctx),
        _ => {
            log::info!("CoCreateInstance: class {clsid:032x} not available");
            // A class Windows has (iids.rs) is a faked feature; others (A3D, EAX drivers
            // audio libraries probe for) aren't on a stock system either.
            let g: [u8; 16] = ctx.memory.read(rclsid);
            let known = crate::faked::guid_name(&g).is_some();
            crate::faked::hit_dyn(
                if known { "class" } else { "class-unknown" },
                "ole32",
                &format!(
                    "CoCreateInstance({}) refused (REGDB_E_CLASSNOTREG)",
                    crate::faked::guid_text(&g)
                ),
            );
            0
        }
    };
    ctx.memory.write::<u32>(ppv, obj);
    if obj == 0 {
        REGDB_E_CLASSNOTREG
    } else {
        0 /* S_OK */
    }
}

/// A GUID as the number its usual text form spells (Data1-Data2-Data3-Data4).
fn read_guid(ctx: &Context, addr: u32) -> u128 {
    let data1 = ctx.memory.read::<u32>(addr) as u128;
    let data2 = ctx.memory.read::<u16>(addr + 4) as u128;
    let data3 = ctx.memory.read::<u16>(addr + 6) as u128;
    let data4 = u64::from_be_bytes(ctx.memory[addr + 8..][..8].try_into().unwrap()) as u128;
    data1 << 96 | data2 << 80 | data3 << 64 | data4
}

#[win32_derive::dllexport]
pub fn CoCreateGuid(ctx: &mut Context, pguid: u32) -> u32 /* HRESULT */ {
    // A version-4-shaped GUID from the clock; uniqueness within a run is all that's needed.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = host::host().time_ns();
    let mut x = t ^ (n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    for i in 0..4 {
        x = x
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ctx.memory.write::<u32>(pguid + 4 * i, (x >> 32) as u32);
    }
    0 // S_OK
}

// --- unimplemented (generated: Warcraft II Remastered's imports) ---
// Each reports the call and returns its failure value, or succeeds silently where doing
// nothing is right.

#[win32_derive::dllexport]
pub fn CLSIDFromString(_ctx: &mut Context, a0: u32, a1: u32) -> u32 {
    crate::unimplemented_call!("ole32!CLSIDFromString", 0x800401f3u32, a0, a1)
}

#[win32_derive::dllexport]
pub fn CoInitializeEx(_ctx: &mut Context, _a0: u32, _a1: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn CoTaskMemFree(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

#[win32_derive::dllexport]
pub fn PropVariantClear(_ctx: &mut Context, _a0: u32) -> u32 {
    0x0
}

/// StringFromGUID2: "{XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX}" as UTF-16; its length with the NUL
/// (39), or 0 if `cchMax` is too small.
#[win32_derive::dllexport]
pub fn StringFromGUID2(ctx: &mut Context, rguid: u32, lpsz: u32, cchMax: i32) -> i32 {
    let g: [u8; 16] = ctx.memory.read(rguid);
    let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let d2 = u16::from_le_bytes([g[4], g[5]]);
    let d3 = u16::from_le_bytes([g[6], g[7]]);
    let s = format!(
        "{{{d1:08X}-{d2:04X}-{d3:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g[8], g[9], g[10], g[11], g[12], g[13], g[14], g[15]
    );
    if cchMax < s.len() as i32 + 1 {
        return 0;
    }
    for (i, c) in s.encode_utf16().chain(std::iter::once(0)).enumerate() {
        ctx.memory.write::<u16>(lpsz + 2 * i as u32, c);
    }
    s.len() as i32 + 1
}

/// CoSetProxyBlanket: no proxies are handed out (CoCreateInstance makes local objects only).
#[win32_derive::dllexport]
pub fn CoSetProxyBlanket(
    _ctx: &mut Context,
    _pProxy: u32,
    _dwAuthnSvc: u32,
    _dwAuthzSvc: u32,
    _pServerPrincName: u32,
    _dwAuthnLevel: u32,
    _dwImpLevel: u32,
    _pAuthInfo: u32,
    _dwCapabilities: u32,
) -> u32 {
    0
}
