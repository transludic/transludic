use runtime::Context;

#[win32_derive::dllexport]
pub fn CoInitialize(_ctx: &mut Context, _pvReserved: u32) -> u32 /* HRESULT */ {
    0 // S_OK
}

#[win32_derive::dllexport]
pub fn CoUninitialize(_ctx: &mut Context) {}

#[win32_derive::dllexport]
pub fn CoCreateInstance(
    _ctx: &mut Context,
    _rclsid: u32,
    _pUnkOuter: u32,
    _dwClsContext: u32,
    _riid: u32,
    _ppv: u32,
) -> u32 /* HRESULT */ {
    todo!("CoCreateInstance")
}

#[win32_derive::dllexport]
pub fn CoCreateGuid(ctx: &mut Context, pguid: u32) -> u32 /* HRESULT */ {
    // A version-4-shaped GUID from the clock; uniqueness within a run is all that's needed.
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let t = host::host().time_ns();
    let mut x = t ^ (n.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    for i in 0..4 {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ctx.memory.write::<u32>(pguid + 4 * i, (x >> 32) as u32);
    }
    0 // S_OK
}
