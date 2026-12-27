/* Benchmark 4: tls_lasterror_tid
 * TlsSetValue, TlsGetValue, SetLastError, GetLastError, GetCurrentThreadId (1T & 4T).
 */
#include "common.h"

typedef struct {
    DWORD tls_idx;
    uint32_t iters;
    BenchStartGate *gate;
    uint32_t check;
} TlsArg;

static uint32_t run_tls_loop(DWORD tls_idx, uint32_t iters) {
    uint32_t acc = 0;
    uint32_t i;
    DWORD self_tid = GetCurrentThreadId();
    for (i = 0; i < iters; i++) {
        uint32_t v = (i * 2654435761u) ^ 0x55aa55aau;
        DWORD got_err;
        DWORD got_tid;
        uint32_t got_tls;
        TlsSetValue(tls_idx, (LPVOID)(uintptr_t)v);
        got_tls = (uint32_t)(uintptr_t)TlsGetValue(tls_idx);
        SetLastError(i & 0xfffu);
        got_err = GetLastError();
        got_tid = GetCurrentThreadId();
        acc += (got_tls ^ got_err) + (got_tid == self_tid ? 1u : 0u);
    }
    return acc;
}

static DWORD WINAPI tls_worker(LPVOID p) {
    TlsArg *a = (TlsArg *)p;
    gate_ready_and_wait(a->gate);
    a->check = run_tls_loop(a->tls_idx, a->iters);
    return 0;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    DWORD tls_idx = TlsAlloc();
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters_1t = 1000000u;
    const uint32_t iters_4t = 500000u;
    BenchStartGate gate;
    TlsArg args[4];
    HANDLE threads[4];
    int i;

    if (tls_idx == TLS_OUT_OF_INDEXES) bench_fail("TlsAlloc");

    /* Warmup */
    (void)run_tls_loop(tls_idx, 10000u);

    /* 1T: 5 WinAPI calls per iteration */
    t0 = bench_qpc_now();
    check = run_tls_loop(tls_idx, iters_1t);
    t1 = bench_qpc_now();
    bench_report("tls_lasterror_tid_1t", 5ULL * (uint64_t)iters_1t, t1 - t0, freq, check);

    /* 4T: 5 WinAPI calls per iteration per thread */
    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        args[i].tls_idx = tls_idx;
        args[i].iters = iters_4t;
        args[i].gate = &gate;
        args[i].check = 0;
        threads[i] = CreateThread(NULL, 0, tls_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread tls");
    }
    t0 = bench_qpc_now();
    gate_release_when_ready(&gate);
    WaitForMultipleObjects(4, threads, TRUE, INFINITE);
    t1 = bench_qpc_now();
    check = 0;
    for (i = 0; i < 4; i++) {
        check += args[i].check;
        CloseHandle(threads[i]);
    }
    gate_destroy(&gate);
    TlsFree(tls_idx);

    bench_report("tls_lasterror_tid_4t", 5ULL * 4ULL * (uint64_t)iters_4t, t1 - t0, freq, check);
}
