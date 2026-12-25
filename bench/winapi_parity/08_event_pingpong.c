/* Benchmark 8: event_pingpong
 * 2 threads alternating SetEvent + WaitForSingleObject (auto-reset events).
 */
#include "common.h"

typedef struct {
    HANDLE ev_ping;
    HANDLE ev_pong;
    volatile uint32_t *payload;
    uint32_t rounds;
    uint32_t check;
} PingArg;

static DWORD WINAPI pong_worker(LPVOID p) {
    PingArg *a = (PingArg *)p;
    uint32_t acc = 0;
    uint32_t i;
    for (i = 0; i < a->rounds; i++) {
        if (WaitForSingleObject(a->ev_ping, INFINITE) != WAIT_OBJECT_0) {
            bench_fail("pong WaitForSingleObject");
        }
        acc += *a->payload;
        *a->payload = (*a->payload) ^ 0x5a5a5a5au;
        if (!SetEvent(a->ev_pong)) bench_fail("pong SetEvent");
    }
    a->check = acc;
    return 0;
}

static uint32_t run_pingpong(uint32_t rounds, uint64_t *dt_out) {
    HANDLE ev_ping = CreateEventA(NULL, FALSE, FALSE, NULL);
    HANDLE ev_pong = CreateEventA(NULL, FALSE, FALSE, NULL);
    volatile uint32_t payload = 0;
    PingArg arg;
    HANDLE th;
    uint64_t t0, t1;
    uint32_t acc = 0;
    uint32_t i;

    if (!ev_ping || !ev_pong) bench_fail("CreateEventA pingpong");
    arg.ev_ping = ev_ping;
    arg.ev_pong = ev_pong;
    arg.payload = &payload;
    arg.rounds = rounds;
    arg.check = 0;

    th = CreateThread(NULL, 0, pong_worker, &arg, 0, NULL);
    if (!th) bench_fail("CreateThread pong");

    t0 = bench_qpc_now();
    for (i = 0; i < rounds; i++) {
        payload = i + 1u;
        if (!SetEvent(ev_ping)) bench_fail("ping SetEvent");
        if (WaitForSingleObject(ev_pong, INFINITE) != WAIT_OBJECT_0) {
            bench_fail("ping WaitForSingleObject");
        }
        acc += payload;
    }
    t1 = bench_qpc_now();

    WaitForSingleObject(th, INFINITE);
    CloseHandle(th);
    CloseHandle(ev_ping);
    CloseHandle(ev_pong);
    if (dt_out) *dt_out = t1 - t0;
    return acc ^ arg.check;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    uint64_t dt = 0;
    uint32_t check;
    const uint32_t rounds = 10000u;

    /* Warmup */
    (void)run_pingpong(200u, NULL);

    check = run_pingpong(rounds, &dt);
    /* Each round-trip is 2 wakeups (ping + pong). Report ns per round-trip. */
    bench_report("event_pingpong", (uint64_t)rounds, dt, freq, check);
}
