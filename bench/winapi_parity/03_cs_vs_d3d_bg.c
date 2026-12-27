/* Benchmark 3: cs_vs_d3d_bg
 * Thread A runs continuous background GDI/WinAPI work (memDC BitBlt + Sleep(0))
 * while Thread B executes hot EnterCS / QPC / TlsGetValue / HeapAlloc-Free ops.
 * Directly exposes single-GIL convoy interference vs independent subsystem locks.
 */
#include "common.h"

static volatile LONG g_stop;
static volatile LONG g_bg_ready;
static CRITICAL_SECTION g_cs;

static DWORD WINAPI bg_gdi_worker(LPVOID unused) {
    HDC src_dc, dst_dc;
    HBITMAP src_bmp, dst_bmp;
    HGDIOBJ old_src, old_dst;
    (void)unused;

    src_dc = CreateCompatibleDC(NULL);
    dst_dc = CreateCompatibleDC(NULL);
    src_bmp = CreateCompatibleBitmap(src_dc, 32, 32);
    dst_bmp = CreateCompatibleBitmap(dst_dc, 32, 32);
    old_src = SelectObject(src_dc, src_bmp);
    old_dst = SelectObject(dst_dc, dst_bmp);
    SetPixel(src_dc, 5, 5, RGB(12, 34, 56));

    InterlockedExchangeAdd(&g_bg_ready, 1);
    while (!g_stop) {
        BitBlt(dst_dc, 0, 0, 32, 32, src_dc, 0, 0, SRCCOPY);
        Sleep(0);
    }

    SelectObject(src_dc, old_src);
    SelectObject(dst_dc, old_dst);
    DeleteObject(src_bmp);
    DeleteObject(dst_bmp);
    DeleteDC(src_dc);
    DeleteDC(dst_dc);
    return 0;
}

static uint32_t run_fg(DWORD tls_idx, HANDLE heap, uint32_t iters) {
    uint32_t acc = 0x51a2b3c4u;
    uint32_t i;
    LARGE_INTEGER qpc;
    for (i = 0; i < iters; i++) {
        void *blk;
        uint32_t tv;
        EnterCriticalSection(&g_cs);
        acc += (i & 15u);
        LeaveCriticalSection(&g_cs);
        qpc.QuadPart = 0;
        QueryPerformanceCounter(&qpc);
        tv = (uint32_t)(uintptr_t)TlsGetValue(tls_idx);
        blk = HeapAlloc(heap, 0, 32u + ((i & 7u) << 4));
        if (!blk) bench_fail("HeapAlloc fg");
        ((volatile uint32_t *)blk)[0] = tv ^ i;
        acc ^= ((volatile uint32_t *)blk)[0];
        if (!HeapFree(heap, 0, blk)) bench_fail("HeapFree fg");
        if (qpc.QuadPart == 0) acc ^= 1u;
    }
    return acc;
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    DWORD tls_idx = TlsAlloc();
    HANDLE heap = GetProcessHeap();
    HANDLE bg;
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters = 50000u;

    if (tls_idx == TLS_OUT_OF_INDEXES) bench_fail("TlsAlloc");
    TlsSetValue(tls_idx, (LPVOID)(uintptr_t)0xA5A55A5Au);
    InitializeCriticalSection(&g_cs);

    /* Warmup */
    (void)run_fg(tls_idx, heap, 2000u);

    g_stop = 0;
    g_bg_ready = 0;
    bg = CreateThread(NULL, 0, bg_gdi_worker, NULL, 0, NULL);
    if (!bg) bench_fail("CreateThread bg");
    while (g_bg_ready == 0) Sleep(0);

    t0 = bench_qpc_now();
    check = run_fg(tls_idx, heap, iters);
    t1 = bench_qpc_now();

    InterlockedExchangeAdd(&g_stop, 1);
    WaitForSingleObject(bg, INFINITE);
    CloseHandle(bg);
    DeleteCriticalSection(&g_cs);
    TlsFree(tls_idx);

    bench_report("cs_vs_d3d_bg", (uint64_t)iters, t1 - t0, freq, check);
}
