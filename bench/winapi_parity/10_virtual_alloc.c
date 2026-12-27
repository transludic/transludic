/* Benchmark 10: virtual_alloc
 * VirtualAlloc(MEM_RESERVE|MEM_COMMIT, 64KB) -> touch -> VirtualProtect -> VirtualFree.
 */
#include "common.h"

static uint32_t run_va(uint32_t iters) {
    uint32_t acc = 0x76543210u;
    uint32_t i;
    const SIZE_T chunk = 65536u;

    for (i = 0; i < iters; i++) {
        DWORD old_prot = 0;
        volatile uint32_t *p = (volatile uint32_t *)VirtualAlloc(
            NULL, chunk, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
        if (!p) bench_fail("VirtualAlloc");
        p[0] = i ^ 0xa5a5a5a5u;
        p[(chunk / 4u) - 1u] = i + 17u;
        acc ^= p[0] + p[(chunk / 4u) - 1u];
        if (!VirtualProtect((LPVOID)p, chunk, PAGE_READONLY, &old_prot)) {
            bench_fail("VirtualProtect");
        }
        acc += (old_prot & 0xffu);
        if (!VirtualFree((LPVOID)p, 0, MEM_RELEASE)) {
            bench_fail("VirtualFree");
        }
    }
    return acc;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters = 5000u;

    /* Warmup */
    (void)run_va(100u);

    t0 = bench_qpc_now();
    check = run_va(iters);
    t1 = bench_qpc_now();

    bench_report("virtual_alloc", (uint64_t)iters, t1 - t0, freq, check);
}
