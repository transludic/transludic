/* Benchmark 5: interlocked_ops
 * Real kernel32.dll IAT calls: InterlockedIncrement, InterlockedExchangeAdd,
 * InterlockedCompareExchange (1T, 4T disjoint cache lines, 4T shared).
 */
#include "common.h"

typedef struct {
    volatile LONG val;
    char pad[60];
} PaddedLong;

typedef struct {
    volatile LONG *target;
    uint32_t iters;
    BenchStartGate *gate;
} InterlockedArg;

static uint32_t run_interlocked_1t(volatile LONG *target, uint32_t iters) {
    uint32_t i;
    *target = 0;
    for (i = 0; i < iters; i++) {
        LONG cur = InterlockedIncrement(target);
        LONG prev = InterlockedExchangeAdd(target, 2);
        (void)InterlockedCompareExchange(target, prev + 3, cur + 2);
    }
    return (uint32_t)(*target);
}

static DWORD WINAPI interlocked_worker(LPVOID p) {
    InterlockedArg *a = (InterlockedArg *)p;
    uint32_t i;
    gate_ready_and_wait(a->gate);
    for (i = 0; i < a->iters; i++) {
        LONG old;
        InterlockedIncrement(a->target);
        InterlockedExchangeAdd(a->target, 2);
        /* CAS loop to add 1 reliably even under contention */
        do {
            old = *a->target;
        } while (InterlockedCompareExchange(a->target, old + 1, old) != old);
    }
    return 0;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    static PaddedLong slots[4];
    static PaddedLong shared;
    BenchStartGate gate;
    InterlockedArg args[4];
    HANDLE threads[4];
    uint64_t t0, t1;
    uint32_t check;
    int i;
    const uint32_t iters_1t = 1000000u;
    const uint32_t iters_4t_dis = 250000u;
    const uint32_t iters_4t_shr = 100000u;

    /* Warmup */
    (void)run_interlocked_1t(&slots[0].val, 10000u);

    /* 1T */
    t0 = bench_qpc_now();
    check = run_interlocked_1t(&slots[0].val, iters_1t);
    t1 = bench_qpc_now();
    bench_report("interlocked_1t", 3ULL * (uint64_t)iters_1t, t1 - t0, freq, check);

    /* 4T disjoint */
    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        slots[i].val = 0;
        args[i].target = &slots[i].val;
        args[i].iters = iters_4t_dis;
        args[i].gate = &gate;
        threads[i] = CreateThread(NULL, 0, interlocked_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread interlocked_dis");
    }
    t0 = bench_qpc_now();
    gate_release_when_ready(&gate);
    WaitForMultipleObjects(4, threads, TRUE, INFINITE);
    t1 = bench_qpc_now();
    check = 0;
    for (i = 0; i < 4; i++) {
        check += (uint32_t)slots[i].val;
        CloseHandle(threads[i]);
    }
    gate_destroy(&gate);
    bench_report("interlocked_4t_disjoint", 3ULL * 4ULL * (uint64_t)iters_4t_dis, t1 - t0, freq, check);

    /* 4T shared */
    shared.val = 0;
    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        args[i].target = &shared.val;
        args[i].iters = iters_4t_shr;
        args[i].gate = &gate;
        threads[i] = CreateThread(NULL, 0, interlocked_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread interlocked_shr");
    }
    t0 = bench_qpc_now();
    gate_release_when_ready(&gate);
    WaitForMultipleObjects(4, threads, TRUE, INFINITE);
    t1 = bench_qpc_now();
    for (i = 0; i < 4; i++) CloseHandle(threads[i]);
    gate_destroy(&gate);
    check = (uint32_t)shared.val;
    if (check != 4u * 4u * iters_4t_shr) bench_fail("interlocked_4t_shared mismatch");
    bench_report("interlocked_4t_shared", 3ULL * 4ULL * (uint64_t)iters_4t_shr, t1 - t0, freq, check);
}
