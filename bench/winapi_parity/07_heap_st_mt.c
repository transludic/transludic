/* Benchmark 7: heap_st_mt
 * HeapAlloc + HeapSize + HeapFree across 16B-4KB:
 *   heap_st:    1T on GetProcessHeap()
 *   heap_mt_4t: 4T on 4 independent HeapCreate() heaps
 */
#include "common.h"

static const uint32_t k_sizes[8] = { 16, 32, 64, 128, 256, 512, 1024, 4096 };

typedef struct {
    uint32_t iters;
    BenchStartGate *gate;
    uint32_t check;
} HeapArg;

static uint32_t run_heap_loop(HANDLE heap, uint32_t iters) {
    void *ring[16];
    uint32_t ring_sz[16];
    uint32_t acc = 0x31415926u;
    uint32_t i;

    for (i = 0; i < 16; i++) {
        ring[i] = NULL;
        ring_sz[i] = 0;
    }

    for (i = 0; i < iters; i++) {
        uint32_t slot = i & 15u;
        uint32_t sz = k_sizes[(i >> 4) & 7u];
        unsigned char *p;
        SIZE_T got_sz;

        if (ring[slot]) {
            unsigned char *old = (unsigned char *)ring[slot];
            acc ^= (uint32_t)old[0] + ((uint32_t)old[ring_sz[slot] - 1] << 8);
            if (!HeapFree(heap, 0, old)) bench_fail("HeapFree");
            ring[slot] = NULL;
        }
        p = (unsigned char *)HeapAlloc(heap, 0, sz);
        if (!p) bench_fail("HeapAlloc");
        got_sz = HeapSize(heap, 0, p);
        if (got_sz != (SIZE_T)sz) bench_fail("HeapSize mismatch");
        p[0] = (unsigned char)(i & 0xffu);
        p[sz - 1] = (unsigned char)((i ^ 0x5au) & 0xffu);
        ring[slot] = p;
        ring_sz[slot] = sz;
        acc = (acc * 1664525u + (uint32_t)got_sz);
    }

    for (i = 0; i < 16; i++) {
        if (ring[i]) {
            unsigned char *old = (unsigned char *)ring[i];
            acc ^= (uint32_t)old[0] + ((uint32_t)old[ring_sz[i] - 1] << 8);
            if (!HeapFree(heap, 0, old)) bench_fail("HeapFree drain");
        }
    }
    return acc;
}

static DWORD WINAPI heap_mt_worker(LPVOID p) {
    HeapArg *a = (HeapArg *)p;
    HANDLE h = HeapCreate(0, 0, 0);
    if (!h) bench_fail("HeapCreate");
    gate_ready_and_wait(a->gate);
    a->check = run_heap_loop(h, a->iters);
    if (!HeapDestroy(h)) bench_fail("HeapDestroy");
    return 0;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    HANDLE proc_heap = GetProcessHeap();
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters_st = 150000u;
    const uint32_t iters_mt = 75000u;
    BenchStartGate gate;
    HeapArg args[4];
    HANDLE threads[4];
    int i;

    /* Warmup */
    (void)run_heap_loop(proc_heap, 2000u);

    /* 1T process heap */
    t0 = bench_qpc_now();
    check = run_heap_loop(proc_heap, iters_st);
    t1 = bench_qpc_now();
    bench_report("heap_st", (uint64_t)iters_st, t1 - t0, freq, check);

    /* 4T separate heaps */
    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        args[i].iters = iters_mt;
        args[i].gate = &gate;
        args[i].check = 0;
        threads[i] = CreateThread(NULL, 0, heap_mt_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread heap_mt");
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

    bench_report("heap_mt_4t", 4ULL * (uint64_t)iters_mt, t1 - t0, freq, check);
}
