/* Benchmark 12: gdi_d3d_dispatch
 * Headless GDI memory-DC dispatch overhead:
 *   GetStockObject + SetPixel + GetPixel + BitBlt (memDC -> memDC).
 */
#include "common.h"

static uint32_t run_gdi(HDC src_dc, HDC dst_dc, uint32_t iters) {
    uint32_t acc = 0x13579bdfu;
    uint32_t i;

    for (i = 0; i < iters; i++) {
        int x = (int)(i & 31u);
        int y = (int)((i >> 5) & 31u);
        COLORREF c = RGB((i * 3u) & 0xffu, (i * 7u) & 0xffu, (i * 11u) & 0xffu);
        HGDIOBJ brush = GetStockObject((int)(i & 3u));
        COLORREF prev = SetPixel(src_dc, x, y, c);
        COLORREF got;
        if (!BitBlt(dst_dc, x, y, 4, 4, src_dc, x, y, SRCCOPY)) {
            bench_fail("BitBlt");
        }
        got = GetPixel(dst_dc, x, y);
        acc = (acc * 1664525u + (uint32_t)(got & 0x00ffffffu) + (brush ? 1u : 0u)) ^ (prev == CLR_INVALID ? 0u : 3u);
    }
    return acc;
}

static HBITMAP make_rgb32_dib(HDC hdc, int w, int h) {
    BITMAPINFO bmi;
    void *bits = NULL;
    unsigned char *p = (unsigned char *)&bmi;
    size_t i;
    for (i = 0; i < sizeof(bmi); i++) p[i] = 0;
    bmi.bmiHeader.biSize = sizeof(BITMAPINFOHEADER);
    bmi.bmiHeader.biWidth = w;
    bmi.bmiHeader.biHeight = -h;
    bmi.bmiHeader.biPlanes = 1;
    bmi.bmiHeader.biBitCount = 32;
    bmi.bmiHeader.biCompression = BI_RGB;
    return CreateDIBSection(hdc, &bmi, DIB_RGB_COLORS, &bits, NULL, 0);
}

static void bench_main(void) {
    uint64_t freq = bench_qpc_freq();
    HDC src_dc = CreateCompatibleDC(NULL);
    HDC dst_dc = CreateCompatibleDC(NULL);
    HBITMAP src_bmp, dst_bmp;
    HGDIOBJ old_src, old_dst;
    uint64_t t0, t1;
    uint32_t check;
    const uint32_t iters = 50000u;

    if (!src_dc || !dst_dc) bench_fail("CreateCompatibleDC");
    src_bmp = make_rgb32_dib(src_dc, 64, 64);
    dst_bmp = make_rgb32_dib(dst_dc, 64, 64);
    if (!src_bmp || !dst_bmp) bench_fail("CreateDIBSection");
    old_src = SelectObject(src_dc, src_bmp);
    old_dst = SelectObject(dst_dc, dst_bmp);

    /* Warmup */
    (void)run_gdi(src_dc, dst_dc, 1000u);

    t0 = bench_qpc_now();
    check = run_gdi(src_dc, dst_dc, iters);
    t1 = bench_qpc_now();

    SelectObject(src_dc, old_src);
    SelectObject(dst_dc, old_dst);
    DeleteObject(src_bmp);
    DeleteObject(dst_bmp);
    DeleteDC(src_dc);
    DeleteDC(dst_dc);

    /* 4 GDI calls per iter: GetStockObject, SetPixel, BitBlt, GetPixel */
    bench_report("gdi_d3d_dispatch", 4ULL * (uint64_t)iters, t1 - t0, freq, check);
}
