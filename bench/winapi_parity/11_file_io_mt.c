/* Benchmark 11: file_io_mt
 * 4 threads calling SetFilePointer + ReadFile (4KB & 64KB blocks) on 4 independent handles.
 */
#include "common.h"

#define FILE_SIZE 65536u

typedef struct {
    int id;
    uint32_t iters;
    BenchStartGate *gate;
    uint32_t check;
    char path[260];
} FileArg;

static void make_temp_name(char *out, int id) {
    DWORD n = GetTempPathA(200, out);
    static const char suffix[] = "theseus_parity_fio_0.tmp";
    DWORD i = 0;
    if (n == 0 || n > 200) {
        n = 0;
    }
    while (suffix[i]) {
        out[n + i] = suffix[i];
        i++;
    }
    out[n + 19] = (char)('0' + (id & 7));
    out[n + i] = '\0';
}

static DWORD WINAPI file_worker(LPVOID p) {
    FileArg *a = (FileArg *)p;
    unsigned char *buf = (unsigned char *)VirtualAlloc(
        NULL, FILE_SIZE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE);
    HANDLE h;
    DWORD rw = 0;
    uint32_t i, acc = 0;

    if (!buf) bench_fail("VirtualAlloc file buf");
    for (i = 0; i < FILE_SIZE; i++) {
        buf[i] = (unsigned char)((i * 131u + (uint32_t)a->id * 17u) & 0xffu);
    }

    h = CreateFileA(a->path, GENERIC_READ | GENERIC_WRITE, 0, NULL,
                    CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, NULL);
    if (h == INVALID_HANDLE_VALUE) bench_fail("CreateFileA write");
    if (!WriteFile(h, buf, FILE_SIZE, &rw, NULL) || rw != FILE_SIZE) {
        bench_fail("WriteFile");
    }

    gate_ready_and_wait(a->gate);

    for (i = 0; i < a->iters; i++) {
        DWORD got = 0;
        if (SetFilePointer(h, (LONG)((i & 15u) * 4096u), NULL, FILE_BEGIN) == INVALID_SET_FILE_POINTER) {
            bench_fail("SetFilePointer 4k");
        }
        if (!ReadFile(h, buf, 4096u, &got, NULL) || got != 4096u) {
            bench_fail("ReadFile 4k");
        }
        acc = (acc * 31u) + buf[0] + buf[2047] + buf[4095];

        if (SetFilePointer(h, 0, NULL, FILE_BEGIN) == INVALID_SET_FILE_POINTER) {
            bench_fail("SetFilePointer 64k");
        }
        if (!ReadFile(h, buf, FILE_SIZE, &got, NULL) || got != FILE_SIZE) {
            bench_fail("ReadFile 64k");
        }
        acc = (acc * 31u) + buf[0] + buf[32768] + buf[FILE_SIZE - 1u];
    }

    CloseHandle(h);
    DeleteFileA(a->path);
    VirtualFree(buf, 0, MEM_RELEASE);
    a->check = acc;
    return 0;
}

static uint32_t run_fio(uint32_t iters_per_thread, uint64_t *dt_out) {
    BenchStartGate gate;
    FileArg args[4];
    HANDLE threads[4];
    uint64_t t0, t1;
    uint32_t check = 0;
    int i;

    gate_init(&gate, 4);
    for (i = 0; i < 4; i++) {
        args[i].id = i;
        args[i].iters = iters_per_thread;
        args[i].gate = &gate;
        args[i].check = 0;
        make_temp_name(args[i].path, i);
        threads[i] = CreateThread(NULL, 0, file_worker, &args[i], 0, NULL);
        if (!threads[i]) bench_fail("CreateThread file_worker");
    }
    t0 = bench_qpc_now();
    gate_release_when_ready(&gate);
    WaitForMultipleObjects(4, threads, TRUE, INFINITE);
    t1 = bench_qpc_now();
    for (i = 0; i < 4; i++) {
        check ^= args[i].check;
        CloseHandle(threads[i]);
    }
    gate_destroy(&gate);
    if (dt_out) *dt_out = t1 - t0;
    return check;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    uint64_t dt = 0;
    uint32_t check;
    const uint32_t iters = 1500u;

    /* Warmup */
    (void)run_fio(50u, NULL);

    check = run_fio(iters, &dt);
    /* 2 ReadFile ops per iter * 4 threads */
    bench_report("file_io_mt", 2ULL * 4ULL * (uint64_t)iters, dt, freq, check);
}
