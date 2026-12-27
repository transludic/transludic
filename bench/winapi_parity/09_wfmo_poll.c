/* Benchmark 9: wfmo_poll
 * WaitForMultipleObjects(4, ..., FALSE, 0) non-blocking poll + 2T signaled wakeup.
 */
#include "common.h"

typedef struct {
    HANDLE evs[4];
    HANDLE ack;
    uint32_t rounds;
    uint32_t check;
} WfmoArg;

static uint32_t run_poll(HANDLE evs[4], uint32_t iters) {
    uint32_t acc = 0;
    uint32_t i;
    for (i = 0; i < iters; i++) {
        DWORD r = WaitForMultipleObjects(4, evs, FALSE, 0);
        if (r != WAIT_OBJECT_0 + 2u) bench_fail("WFMO poll unexpected");
        acc += r + (i & 3u);
    }
    return acc;
}

static DWORD WINAPI wfmo_waiter(LPVOID p) {
    WfmoArg *a = (WfmoArg *)p;
    uint32_t acc = 0;
    uint32_t i;
    for (i = 0; i < a->rounds; i++) {
        DWORD r = WaitForMultipleObjects(4, a->evs, FALSE, INFINITE);
        if (r != WAIT_OBJECT_0 + (i & 3u)) bench_fail("WFMO 2t unexpected");
        acc = (acc * 33u) + (r - WAIT_OBJECT_0 + 1u);
        if (!SetEvent(a->ack)) bench_fail("WFMO ack");
    }
    a->check = acc;
    return 0;
}

static uint32_t run_wfmo_2t(uint32_t rounds, uint64_t *dt_out) {
    WfmoArg arg;
    HANDLE th;
    uint64_t t0, t1;
    uint32_t i;

    for (i = 0; i < 4; i++) {
        arg.evs[i] = CreateEventA(NULL, FALSE, FALSE, NULL);
        if (!arg.evs[i]) bench_fail("CreateEventA wfmo_2t");
    }
    arg.ack = CreateEventA(NULL, FALSE, FALSE, NULL);
    if (!arg.ack) bench_fail("CreateEventA ack");
    arg.rounds = rounds;
    arg.check = 0;

    th = CreateThread(NULL, 0, wfmo_waiter, &arg, 0, NULL);
    if (!th) bench_fail("CreateThread wfmo_waiter");

    t0 = bench_qpc_now();
    for (i = 0; i < rounds; i++) {
        if (!SetEvent(arg.evs[i & 3u])) bench_fail("SetEvent wfmo_2t");
        if (WaitForSingleObject(arg.ack, INFINITE) != WAIT_OBJECT_0) {
            bench_fail("WaitForSingleObject ack");
        }
    }
    t1 = bench_qpc_now();

    WaitForSingleObject(th, INFINITE);
    CloseHandle(th);
    for (i = 0; i < 4; i++) CloseHandle(arg.evs[i]);
    CloseHandle(arg.ack);
    if (dt_out) *dt_out = t1 - t0;
    return arg.check;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    HANDLE evs[4];
    uint64_t t0, t1, dt = 0;
    uint32_t check;
    int i;
    const uint32_t poll_iters = 50000u;
    const uint32_t rounds_2t = 8000u;

    for (i = 0; i < 4; i++) {
        evs[i] = CreateEventA(NULL, TRUE, i == 2 ? TRUE : FALSE, NULL);
        if (!evs[i]) bench_fail("CreateEventA poll");
    }

    /* Warmup */
    (void)run_poll(evs, 2000u);

    t0 = bench_qpc_now();
    check = run_poll(evs, poll_iters);
    t1 = bench_qpc_now();
    bench_report("wfmo_poll_1t", (uint64_t)poll_iters, t1 - t0, freq, check);

    for (i = 0; i < 4; i++) CloseHandle(evs[i]);

    /* Warmup 2T */
    (void)run_wfmo_2t(200u, NULL);

    check = run_wfmo_2t(rounds_2t, &dt);
    bench_report("wfmo_signal_2t", (uint64_t)rounds_2t, dt, freq, check);
}
