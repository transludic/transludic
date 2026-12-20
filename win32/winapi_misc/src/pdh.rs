//! pdh.dll: performance-data queries with no performance counters. A query opens and closes as
//! on Windows, but every counter path is PDH_CSTATUS_NO_COUNTER (Wine and Windows know
//! "\Processor(_Total)\% Processor Time" and "\System\System Up Time"; refusing them is
//! logged through faked.rs), so a query never has data.

use runtime::Context;

const ERROR_SUCCESS: u32 = 0;
const PDH_NO_DATA: u32 = 0x8000_07d5;
const PDH_CSTATUS_NO_COUNTER: u32 = 0xc000_0bb9;
const PDH_INVALID_HANDLE: u32 = 0xc000_0bbc;
const PDH_INVALID_ARGUMENT: u32 = 0xc000_0bbd;

/// The open queries' handles (never a guest address: Wine's are heap pointers it checks by a
/// magic number, so a stray pointer is PDH_INVALID_HANDLE either way).
static QUERIES: std::sync::Mutex<Vec<u32>> = std::sync::Mutex::new(Vec::new());
static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

fn queries() -> std::sync::MutexGuard<'static, Vec<u32>> {
    QUERIES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn is_query(h: u32) -> bool {
    h != 0 && queries().contains(&h)
}

/// PdhOpenQueryA: a new query in `*phQuery`. NULL phQuery: PDH_INVALID_ARGUMENT. A data source
/// (a log file) isn't supported: PDH_INVALID_ARGUMENT, as Wine.
// Wine: dlls/pdh/pdh_main.c PdhOpenQueryA -> PdhOpenQueryW (!handle: PDH_INVALID_ARGUMENT; a
// source: FIXME, PDH_INVALID_ARGUMENT); tests/pdh.c test_PdhOpenQueryA
#[win32_derive::dllexport]
pub fn PdhOpenQueryA(ctx: &mut Context, szDataSource: u32, dwUserData: u32, phQuery: u32) -> u32 {
    if phQuery == 0 {
        return PDH_INVALID_ARGUMENT;
    }
    if szDataSource != 0 {
        crate::faked::faked!(
            kind: "differs",
            "pdh",
            "PdhOpenQueryA: log-file data sources aren't supported (PDH_INVALID_ARGUMENT, as Wine)"
        );
        return PDH_INVALID_ARGUMENT;
    }
    let _ = dwUserData;
    let h = 0x00d0_0004u32.wrapping_add(
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            .wrapping_mul(4),
    );
    if !crate::guest::write_user(&mut ctx.memory, phQuery, &h.to_le_bytes()) {
        crate::guest::bad_pointer("PdhOpenQueryA", phQuery);
        return PDH_INVALID_ARGUMENT;
    }
    queries().push(h);
    ERROR_SUCCESS
}

/// PdhAddCounterA: no counter path names a counter here: `*phCounter` NULL,
/// PDH_CSTATUS_NO_COUNTER. NULL path or phCounter: PDH_INVALID_ARGUMENT; a query that isn't
/// open: PDH_INVALID_HANDLE.
// Wine: dlls/pdh/pdh_main.c PdhAddCounterA -> PdhAddCounterW (!path || !hcounter:
// PDH_INVALID_ARGUMENT; then the query's magic: PDH_INVALID_HANDLE; *hcounter = NULL; no
// matching counter_sources entry: PDH_CSTATUS_NO_COUNTER); tests/pdh.c test_PdhAddCounterA
#[win32_derive::dllexport]
pub fn PdhAddCounterA(
    ctx: &mut Context,
    hQuery: u32,
    szFullCounterPath: u32,
    dwUserData: u32,
    phCounter: u32,
) -> u32 {
    if szFullCounterPath == 0 || phCounter == 0 {
        return PDH_INVALID_ARGUMENT;
    }
    if !is_query(hQuery) {
        return PDH_INVALID_HANDLE;
    }
    let _ = dwUserData;
    if !crate::guest::write_user(&mut ctx.memory, phCounter, &0u32.to_le_bytes()) {
        crate::guest::bad_pointer("PdhAddCounterA", phCounter);
        return PDH_INVALID_ARGUMENT;
    }
    crate::faked::faked!(
        kind: "differs",
        "pdh",
        "PdhAddCounterA: no performance counters (Wine and Windows have processor time and system up time)"
    );
    log::warn!(
        "PdhAddCounterA({:?}): PDH_CSTATUS_NO_COUNTER",
        ctx.memory.read_str(szFullCounterPath)
    );
    PDH_CSTATUS_NO_COUNTER
}

/// PdhCollectQueryData: a query (which has no counters here): PDH_NO_DATA; anything else:
/// PDH_INVALID_HANDLE.
// Wine: dlls/pdh/pdh_main.c PdhCollectQueryData (bad magic: PDH_INVALID_HANDLE; no counters:
// PDH_NO_DATA); tests/pdh.c test_PdhAddCounterA (NULL, a counter: PDH_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn PdhCollectQueryData(_ctx: &mut Context, hQuery: u32) -> u32 {
    if !is_query(hQuery) {
        return PDH_INVALID_HANDLE;
    }
    PDH_NO_DATA
}

/// PdhCloseQuery: close an open query (ERROR_SUCCESS); anything else, including a query
/// already closed: PDH_INVALID_HANDLE.
// Wine: dlls/pdh/pdh_main.c PdhCloseQuery; tests/pdh.c test_PdhOpenQueryA (NULL, 0xdeadbeef,
// the handle's address, a second close: PDH_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn PdhCloseQuery(_ctx: &mut Context, hQuery: u32) -> u32 {
    let mut q = queries();
    let before = q.len();
    q.retain(|&h| h != hQuery);
    if q.len() == before {
        return PDH_INVALID_HANDLE;
    }
    ERROR_SUCCESS
}

/// PdhGetFormattedCounterValue: NULL value: PDH_INVALID_ARGUMENT; otherwise the counter isn't
/// one (none can be made here): PDH_INVALID_HANDLE.
// Wine: dlls/pdh/pdh_main.c PdhGetFormattedCounterValue (!value: PDH_INVALID_ARGUMENT; bad
// counter magic: PDH_INVALID_HANDLE)
#[win32_derive::dllexport]
pub fn PdhGetFormattedCounterValue(
    _ctx: &mut Context,
    hCounter: u32,
    dwFormat: u32,
    lpdwType: u32,
    pValue: u32,
) -> u32 {
    let _ = (hCounter, dwFormat, lpdwType);
    if pValue == 0 {
        return PDH_INVALID_ARGUMENT;
    }
    PDH_INVALID_HANDLE
}

#[cfg(test)]
mod tests {
    use super::*;

    // Wine: dlls/pdh/tests/pdh.c test_PdhOpenQueryA and test_PdhAddCounterA, with
    // "\System\Nonexistent Counter"'s PDH_CSTATUS_NO_COUNTER (and *counter NULL) for every path.
    #[test]
    fn queries_without_counters() {
        let mut ctx = crate::test_util::context();
        let (query, counter, path) = (0x2000, 0x2004, 0x2100);
        assert!(crate::guest::write_bytes(
            &mut ctx.memory,
            path,
            b"\\System\\System Up Time\0"
        ));
        assert_eq!(PdhOpenQueryA(&mut ctx, 0, 0, 0), PDH_INVALID_ARGUMENT);
        assert_eq!(PdhOpenQueryA(&mut ctx, 0, 0, query), ERROR_SUCCESS);
        let q = ctx.memory.read::<u32>(query);
        assert_eq!(PdhCloseQuery(&mut ctx, 0), PDH_INVALID_HANDLE);
        assert_eq!(PdhCloseQuery(&mut ctx, 0xdead_beef), PDH_INVALID_HANDLE);
        assert_eq!(PdhCloseQuery(&mut ctx, query), PDH_INVALID_HANDLE);

        assert_eq!(
            PdhAddCounterA(&mut ctx, 0, path, 0, 0),
            PDH_INVALID_ARGUMENT
        );
        assert_eq!(
            PdhAddCounterA(&mut ctx, 0, path, 0, counter),
            PDH_INVALID_HANDLE
        );
        assert_eq!(
            PdhAddCounterA(&mut ctx, q, 0, 0, counter),
            PDH_INVALID_ARGUMENT
        );
        assert_eq!(
            PdhAddCounterA(&mut ctx, q, path, 0, 0),
            PDH_INVALID_ARGUMENT
        );
        ctx.memory.write::<u32>(counter, 0xdead_beef);
        assert_eq!(
            PdhAddCounterA(&mut ctx, q, path, 0, counter),
            PDH_CSTATUS_NO_COUNTER
        );
        assert_eq!(ctx.memory.read::<u32>(counter), 0);

        assert_eq!(PdhCollectQueryData(&mut ctx, 0), PDH_INVALID_HANDLE);
        assert_eq!(PdhCollectQueryData(&mut ctx, q), PDH_NO_DATA);
        assert_eq!(
            PdhGetFormattedCounterValue(&mut ctx, 0, 0x200, 0, 0),
            PDH_INVALID_ARGUMENT
        );
        assert_eq!(
            PdhGetFormattedCounterValue(&mut ctx, 0, 0x200, 0, 0x2200),
            PDH_INVALID_HANDLE
        );

        assert_eq!(PdhCloseQuery(&mut ctx, q), ERROR_SUCCESS);
        assert_eq!(PdhCloseQuery(&mut ctx, q), PDH_INVALID_HANDLE);
        assert_eq!(PdhCollectQueryData(&mut ctx, q), PDH_INVALID_HANDLE);
        assert!(
            crate::faked::snapshot()
                .iter()
                .any(|(_, area, what, _)| *area == "pdh" && what.contains("PdhAddCounterA"))
        );
    }
}
