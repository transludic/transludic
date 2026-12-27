/* Common minimal no-CRT harness for Win32 WinAPI parity microbenchmarks.
 * Compiled as 32-bit x86 PE with i686-w64-mingw32-gcc -O2 -mno-sse -mno-sse2 -mfpmath=387
 * -nostdlib -mno-stack-arg-probe -Wl,--subsystem,console -e _bench_entry -lkernel32 ...
 *
 * Output format (one row per sub-benchmark, deterministic check= value for oracle parity):
 *   bench: start
 *   <name>  check=<u32>  ops=<u64>  ns_op=<X.XX>  ms=<Y.YY>
 *   bench: done
 */
#ifndef WINAPI_PARITY_COMMON_H
#define WINAPI_PARITY_COMMON_H

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>

/* Force real kernel32.dll IAT imports for Interlocked* rather than MinGW inline intrinsics. */
#ifdef InterlockedIncrement
#undef InterlockedIncrement
#endif
#ifdef InterlockedExchangeAdd
#undef InterlockedExchangeAdd
#endif
#ifdef InterlockedCompareExchange
#undef InterlockedCompareExchange
#endif

__declspec(dllimport) LONG WINAPI InterlockedIncrement(volatile LONG *Addend);
__declspec(dllimport) LONG WINAPI InterlockedExchangeAdd(volatile LONG *Addend, LONG Value);
__declspec(dllimport) LONG WINAPI InterlockedCompareExchange(volatile LONG *Destination, LONG Exchange, LONG Comperand);

static HANDLE g_stdout;

static inline void bench_write_raw(const char *buf, DWORD len) {
    DWORD written = 0;
    WriteFile(g_stdout, buf, len, &written, NULL);
}

static inline void bench_puts_raw(const char *s) {
    DWORD n = 0;
    while (s[n]) n++;
    bench_write_raw(s, n);
}

/* Pure integer 64-bit unsigned division (avoids libgcc ___udivdi3 under -nostdlib). */
static inline uint64_t bench_udiv64(uint64_t n, uint64_t d, uint64_t *rem_out) {
    uint64_t q = 0, r = 0;
    int i;
    if (d == 0) {
        if (rem_out) *rem_out = 0;
        return 0;
    }
    for (i = 63; i >= 0; i--) {
        r = (r << 1) | ((n >> i) & 1ULL);
        if (r >= d) {
            r -= d;
            q |= (1ULL << i);
        }
    }
    if (rem_out) *rem_out = r;
    return q;
}

static inline void bench_print_u64(uint64_t v) {
    char tmp[32];
    int len = 0;
    if (v == 0) {
        bench_write_raw("0", 1);
        return;
    }
    while (v > 0) {
        uint64_t rem = 0;
        v = bench_udiv64(v, 10, &rem);
        tmp[len++] = (char)('0' + (int)rem);
    }
    while (len > 0) {
        len--;
        bench_write_raw(&tmp[len], 1);
    }
}

static inline void bench_print_fixed2(uint64_t scaled_x100) {
    uint64_t frac = 0;
    uint64_t whole = bench_udiv64(scaled_x100, 100, &frac);
    char fbuf[3];
    uint64_t f1 = 0, f0 = 0;
    f1 = bench_udiv64(frac, 10, &f0);
    bench_print_u64(whole);
    fbuf[0] = '.';
    fbuf[1] = (char)('0' + (int)f1);
    fbuf[2] = (char)('0' + (int)f0);
    bench_write_raw(fbuf, 3);
}

static inline uint64_t bench_qpc_now(void) {
    LARGE_INTEGER li;
    li.QuadPart = 0;
    QueryPerformanceCounter(&li);
    return (uint64_t)li.QuadPart;
}

static inline uint64_t bench_qpc_freq(void) {
    LARGE_INTEGER li;
    li.QuadPart = 1;
    QueryPerformanceFrequency(&li);
    return li.QuadPart > 0 ? (uint64_t)li.QuadPart : 1ULL;
}

static inline uint64_t bench_ticks_to_ns(uint64_t dt, uint64_t freq) {
    uint64_t rem = 0;
    uint64_t sec = bench_udiv64(dt, freq, &rem);
    /* Prevent overflow when rem * 1e9 might exceed u64 (if freq > 1e10). */
    uint64_t sub_ns = bench_udiv64(rem * 1000000000ULL, freq, NULL);
    return sec * 1000000000ULL + sub_ns;
}

static inline void bench_report(const char *name, uint64_t ops, uint64_t dt_ticks, uint64_t freq, uint32_t check) {
    uint64_t ns = bench_ticks_to_ns(dt_ticks, freq);
    uint64_t ns_op_x100 = ops ? bench_udiv64(ns * 100ULL, ops, NULL) : 0;
    uint64_t ms_x100 = bench_udiv64(ns, 10000ULL, NULL);
    bench_puts_raw(name);
    bench_puts_raw("  check=");
    bench_print_u64((uint64_t)check);
    bench_puts_raw("  ops=");
    bench_print_u64(ops);
    bench_puts_raw("  ns_op=");
    bench_print_fixed2(ns_op_x100);
    bench_puts_raw("  ms=");
    bench_print_fixed2(ms_x100);
    bench_puts_raw("\n");
}

static inline void bench_fail(const char *msg) {
    bench_puts_raw("FAIL: ");
    bench_puts_raw(msg);
    bench_puts_raw("\n");
    ExitProcess(1);
}

/* Simple reusable start barrier so worker threads begin simultaneously. */
typedef struct {
    volatile LONG remaining;
    HANDLE go_event;
} BenchStartGate;

static inline void gate_init(BenchStartGate *g, LONG n_threads) {
    g->remaining = n_threads;
    g->go_event = CreateEventA(NULL, TRUE, FALSE, NULL);
    if (!g->go_event) bench_fail("CreateEventA gate");
}

static inline void gate_ready_and_wait(BenchStartGate *g) {
    InterlockedExchangeAdd(&g->remaining, -1);
    WaitForSingleObject(g->go_event, INFINITE);
}

static inline void gate_release_when_ready(BenchStartGate *g) {
    while (g->remaining > 0) {
        Sleep(0);
    }
    SetEvent(g->go_event);
}

static inline void gate_destroy(BenchStartGate *g) {
    CloseHandle(g->go_event);
}

static void bench_main(void);

void __stdcall bench_entry(void) {
    g_stdout = GetStdHandle(STD_OUTPUT_HANDLE);
    bench_puts_raw("bench: start\n");
    bench_main();
    bench_puts_raw("bench: done\n");
    ExitProcess(0);
}

#endif /* WINAPI_PARITY_COMMON_H */
