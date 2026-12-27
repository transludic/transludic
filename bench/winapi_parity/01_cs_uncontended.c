/* Benchmark 1: cs_uncontended
 * Uncontended EnterCriticalSection / LeaveCriticalSection (1T).
 */
#include "common.h"

static CRITICAL_SECTION g_cs;

static uint32_t run_iters(uint32_t n) {
    uint32_t acc = 0x12345678u;
    uint32_t i;
    for (i = 0; i < n; i++) {
        EnterCriticalSection(&g_cs);
        acc = (acc * 1664525u + 1013904223u) ^ i;
        LeaveCriticalSection(&g_cs);
    }
    return acc;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters = 2000000u;

    InitializeCriticalSection(&g_cs);
    (void)run_iters(20000u); /* warmup */
    t0 = bench_qpc_now();
    check = run_iters(iters);
    t1 = bench_qpc_now();
    DeleteCriticalSection(&g_cs);

    bench_report("cs_uncontended", (uint64_t)iters, t1 - t0, freq, check);
}
