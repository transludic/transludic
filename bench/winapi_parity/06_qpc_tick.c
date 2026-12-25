/* Benchmark 6: qpc_tick
 * QueryPerformanceCounter + GetTickCount (1T & 4T).
 */
#include "common.h"

typedef struct {
    uint32_t iters;
    BenchStartGate *gate;
    uint32_t check;
} QpcArg;

static uint32_t run_qpc_loop(uint32_t iters) {
    LARGE_INTEGER prev, cur;
    DWORD prev_tc, cur_tc;
    uint32_t ok = 0;
    uint32_t i;

    prev.QuadPart = 0;
    QueryPerformanceCounter(&prev);
    prev_tc = GetTickCount();
    for (i = 0; i < iters; i++) {
        cur.QuadPart = 0;
        if (QueryPerformanceCounter(&cur) && cur.QuadPart >= prev.QuadPart) {
            ok++;
            prev = cur;
        }
        cur_tc = GetTickCount();
        if ((int32_t)(cur_tc - prev_tc) >= 0) {
            ok++;
            prev_tc = cur_tc;
        }
    }
    return ok;
}

static DWORD WINAPI qpc_worker(LPVOID p) {
    QpcArg *a = (QpcArg *)p;
    gate_ready_and_wait(a->gate);
    a->check = run_qpc_loop(a->iters);
    return 0;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters_1t = 500000u;
    const uint32_t iters_4t = 125000u;
    BenchStartGate gate;
    QpcArg args[4];
    HANDLE threads[4];
    int i;

    /* Warmup */
    (void)run_qpc_loop(5000u);

    /* 1T */
    t0 = bench_qpc_now();
    check = run_qpc_loop(iters_1t);
    t1 = bench_qpc_now();
    bench_report("qpc_tick_1t", 2ULL * (uint64_t)iters_1t, t1 - t0, freq, check);

    /* 4T */
    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        args[i].iters = iters_4t;
        args[i].gate = &gate;
        args[i].check = 0;
        threads[i] = CreateThread(NULL, 0, qpc_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread qpc");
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

    bench_report("qpc_tick_4t", 2ULL * 4ULL * (uint64_t)iters_4t, t1 - t0, freq, check);
}
