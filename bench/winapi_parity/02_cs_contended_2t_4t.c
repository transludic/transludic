/* Benchmark 2: cs_contended_2t_4t
 * Contended 2T & 4T hammering 1 shared CS, plus 4T hammering 4 independent CSes.
 */
#include "common.h"

typedef struct {
    CRITICAL_SECTION cs;
    char pad[64];
} PaddedCS;

typedef struct {
    CRITICAL_SECTION *cs;
    volatile uint32_t *shared_counter;
    BenchStartGate *gate;
    uint32_t iters;
    uint32_t local_check;
} CsWorkerArg;

static DWORD WINAPI cs_shared_worker(LPVOID p) {
    CsWorkerArg *a = (CsWorkerArg *)p;
    uint32_t i;
    gate_ready_and_wait(a->gate);
    for (i = 0; i < a->iters; i++) {
        EnterCriticalSection(a->cs);
        (*a->shared_counter)++;
        LeaveCriticalSection(a->cs);
    }
    return 0;
}

static DWORD WINAPI cs_indep_worker(LPVOID p) {
    CsWorkerArg *a = (CsWorkerArg *)p;
    uint32_t acc = 0x9e3779b9u;
    uint32_t i;
    gate_ready_and_wait(a->gate);
    for (i = 0; i < a->iters; i++) {
        EnterCriticalSection(a->cs);
        acc = (acc + 1u) ^ (i & 0xffu);
        LeaveCriticalSection(a->cs);
    }
    a->local_check = acc;
    return 0;
}

static void run_shared(const char *name, int nthreads, uint32_t iters_per_thread, uint64_t freq) {
    static CRITICAL_SECTION cs;
    volatile uint32_t counter = 0;
    BenchStartGate gate;
    CsWorkerArg args[4];
    HANDLE threads[4];
    uint64_t t0, t1;
    int i;

    InitializeCriticalSection(&cs);
    gate_init(&gate, nthreads);
    for (i = 0; i < nthreads; i++) {
        args[i].cs = &cs;
        args[i].shared_counter = &counter;
        args[i].gate = &gate;
        args[i].iters = iters_per_thread;
        args[i].local_check = 0;
        threads[i] = CreateThread(NULL, 0, cs_shared_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread cs_shared");
    }
    t0 = bench_qpc_now();
    gate_release_when_ready(&gate);
    WaitForMultipleObjects((DWORD)nthreads, threads, TRUE, INFINITE);
    t1 = bench_qpc_now();
    for (i = 0; i < nthreads; i++) CloseHandle(threads[i]);
    gate_destroy(&gate);
    DeleteCriticalSection(&cs);

    if (counter != (uint32_t)nthreads * iters_per_thread) {
        bench_fail("cs_shared counter mismatch");
    }
    if (name) {
        bench_report(name, (uint64_t)nthreads * (uint64_t)iters_per_thread, t1 - t0, freq, counter);
    }
}

static void run_indep(const char *name, uint32_t iters_per_thread, uint64_t freq) {
    static PaddedCS css[4];
    BenchStartGate gate;
    CsWorkerArg args[4];
    HANDLE threads[4];
    uint64_t t0, t1;
    uint32_t check = 0;
    int i;

    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        InitializeCriticalSection(&css[i].cs);
        args[i].cs = &css[i].cs;
        args[i].shared_counter = NULL;
        args[i].gate = &gate;
        args[i].iters = iters_per_thread;
        args[i].local_check = 0;
        threads[i] = CreateThread(NULL, 0, cs_indep_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread cs_indep");
    }
    t0 = bench_qpc_now();
    gate_release_when_ready(&gate);
    WaitForMultipleObjects(4, threads, TRUE, INFINITE);
    t1 = bench_qpc_now();
    for (i = 0; i < 4; i++) {
        check += args[i].local_check;
        CloseHandle(threads[i]);
        DeleteCriticalSection(&css[i].cs);
    }
    gate_destroy(&gate);

    bench_report(name, 4ULL * (uint64_t)iters_per_thread, t1 - t0, freq, check);
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    /* Small warmup */
    run_shared(NULL, 2, 2000u, freq);
    /* Actual runs */
    run_shared("cs_contended_2t", 2, 80000u, freq);
    run_shared("cs_contended_4t", 4, 40000u, freq);
    run_indep("cs_indep_4t", 500000u, freq);
}
