use runtime::Context;

#[win32_derive::dllexport]
pub fn GetTickCount(_ctx: &mut Context) -> u32 {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    host::host().time()
}

#[win32_derive::dllexport]
pub fn Sleep(_ctx: &mut Context, dwMilliseconds: u32) {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    std::thread::sleep(std::time::Duration::from_millis(dwMilliseconds as u64));
}

#[win32_derive::dllexport]
pub fn GetTimeZoneInformation(ctx: &mut Context, lpTimeZoneInformation: crate::Ptr<u8>) -> u32 /* TIME_ZONE_ID */
{
    // TIME_ZONE_INFORMATION is 172 bytes: only the bias (UTC = local + bias, in minutes), as
    // GetLocalTime uses it; no names or daylight saving rules.
    ctx.memory[lpTimeZoneInformation.addr..][..172].fill(0);
    ctx.memory.write::<i32>(lpTimeZoneInformation.addr, -host::wall_clock().1);
    0 // TIME_ZONE_ID_UNKNOWN
}

#[win32_derive::dllexport]
pub fn FileTimeToLocalFileTime(
    ctx: &mut Context,
    lpFileTime: crate::Ptr<u64>,
    lpLocalFileTime: crate::Ptr<u64>,
) -> bool {
    let time = lpFileTime.read(&ctx.memory).unwrap_or(0);
    lpLocalFileTime.write(&mut ctx.memory, time).is_some()
}

#[win32_derive::dllexport]
pub fn FileTimeToSystemTime(
    ctx: &mut Context,
    _lpFileTime: crate::Ptr<u64>,
    lpSystemTime: crate::Ptr<u8>,
) -> bool {
    // SYSTEMTIME is 16 bytes; the game only shows these values incidentally.
    ctx.memory[lpSystemTime.addr..][..16].fill(0);
    true
}

/// Millisecond-resolution performance counter backed by the host clock.
#[win32_derive::dllexport]
pub fn QueryPerformanceCounter(ctx: &mut Context, lpPerformanceCount: crate::Ptr<u64>) -> bool {
    runtime::tsc_resync(); // waits and clock reads: the next rdtsc reads the clock
    let now = host::host().time() as u64;
    lpPerformanceCount.write(&mut ctx.memory, now).unwrap();
    true
}

#[win32_derive::dllexport]
pub fn QueryPerformanceFrequency(ctx: &mut Context, lpFrequency: crate::Ptr<u64>) -> bool {
    lpFrequency.write(&mut ctx.memory, 1000).unwrap();
    true
}
