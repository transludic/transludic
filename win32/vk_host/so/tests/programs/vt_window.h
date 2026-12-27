/* One window, for window.c. Windows: user32. Linux: X11, or no window at all
 * (VK_EXT_headless_surface) when VT_HEADLESS is set. */
#ifndef VT_WINDOW_H
#define VT_WINDOW_H
#include "vt.h"
#ifdef _WIN32
#define WIN_EXT VK_KHR_WIN32_SURFACE_EXTENSION_NAME
typedef struct { long left, top, right, bottom; } RECT;
typedef struct { HWND hwnd; unsigned msg; uintptr_t w; intptr_t l; DWORD time; long x, y; } MSG;
typedef intptr_t(WINAPI_ *WNDPROC)(HWND, unsigned, uintptr_t, intptr_t);
typedef struct { unsigned style; WNDPROC proc; int cls, wnd; HINSTANCE inst; void *icon, *cursor, *brush; const char *menu, *name; } WNDCLASSA;
IMP uint16_t WINAPI_ RegisterClassA(const WNDCLASSA *);
IMP HWND WINAPI_ CreateWindowExA(DWORD, const char *, const char *, DWORD, int, int, int, int, HWND, void *, HINSTANCE, void *);
IMP int WINAPI_ DestroyWindow(HWND);
IMP int WINAPI_ ShowWindow(HWND, int);
IMP int WINAPI_ AdjustWindowRect(RECT *, DWORD, int);
IMP int WINAPI_ SetWindowPos(HWND, HWND, int, int, int, int, unsigned);
IMP int WINAPI_ GetClientRect(HWND, RECT *);
IMP int WINAPI_ PeekMessageA(MSG *, HWND, unsigned, unsigned, unsigned);
IMP intptr_t WINAPI_ DispatchMessageA(const MSG *);
IMP intptr_t WINAPI_ DefWindowProcA(HWND, unsigned, uintptr_t, intptr_t);
IMP HINSTANCE WINAPI_ GetModuleHandleA(const char *);
#define WS_OVERLAPPEDWINDOW 0xcf0000u
static HWND g_win;
static int win_kind(void) { return 'w'; }
static intptr_t WINAPI_ win_proc(HWND h, unsigned m, uintptr_t w, intptr_t l) { return DefWindowProcA(h, m, w, l); }
static void win_pump(void) { MSG m; while (PeekMessageA(&m, 0, 0, 0, 1 /* PM_REMOVE */)) DispatchMessageA(&m); }
static void win_open(uint32_t w, uint32_t h) {
    WNDCLASSA c = {.proc = win_proc, .inst = GetModuleHandleA(0), .name = "vt"};
    RegisterClassA(&c);
    RECT r = {0, 0, (long)w, (long)h};
    AdjustWindowRect(&r, WS_OVERLAPPEDWINDOW, 0);
    g_win = CreateWindowExA(0, "vt", "vt", WS_OVERLAPPEDWINDOW, 20, 20, (int)(r.right - r.left), (int)(r.bottom - r.top), 0, 0, c.inst, 0);
    ShowWindow(g_win, 5 /* SW_SHOW */);
    win_pump();
}
static void win_resize(uint32_t w, uint32_t h) {
    RECT r = {0, 0, (long)w, (long)h};
    AdjustWindowRect(&r, WS_OVERLAPPEDWINDOW, 0);
    SetWindowPos(g_win, 0, 0, 0, (int)(r.right - r.left), (int)(r.bottom - r.top), 0x16 /* NOMOVE NOZORDER NOACTIVATE */);
    win_pump();
}
static int win_minimise(int on) { ShowWindow(g_win, on ? 6 /* SW_MINIMIZE */ : 9 /* SW_RESTORE */); win_pump(); return 1; }
static void win_size(uint32_t *w, uint32_t *h) { RECT r; GetClientRect(g_win, &r); *w = (uint32_t)r.right; *h = (uint32_t)r.bottom; }
static VkResult win_surface(VkInstance i, VkSurfaceKHR *s) {
    VkWin32SurfaceCreateInfoKHR ci = {.sType = VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR, .hinstance = GetModuleHandleA(0), .hwnd = g_win};
    return V(vkCreateWin32SurfaceKHR)(i, &ci, NULL, s);
}
static void win_close(void) { DestroyWindow(g_win); win_pump(); }
#else
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <vulkan/vulkan_xlib.h>
#define WIN_EXT (win_headless() ? VK_EXT_HEADLESS_SURFACE_EXTENSION_NAME : VK_KHR_XLIB_SURFACE_EXTENSION_NAME)
static Display *g_dpy;
static Window g_xwin;
static uint32_t g_w, g_h;
static int win_headless(void) { return getenv("VT_HEADLESS") != NULL; }
static int win_kind(void) { return win_headless() ? 'h' : 'x'; }
static void win_pump(void) { XEvent e; if (g_dpy) { XSync(g_dpy, 0); while (XPending(g_dpy)) XNextEvent(g_dpy, &e); } }
static void win_open(uint32_t w, uint32_t h) {
    g_w = w; g_h = h;
    if (win_headless()) return;
    XInitThreads();
    g_dpy = XOpenDisplay(NULL);
    if (!g_dpy) { say("FAIL no display\n"); vt_failed++; done(); }
    g_xwin = XCreateSimpleWindow(g_dpy, DefaultRootWindow(g_dpy), 20, 20, w, h, 0, 0, 0);
    XSelectInput(g_dpy, g_xwin, StructureNotifyMask);
    XMapWindow(g_dpy, g_xwin);
    XEvent e;
    do XNextEvent(g_dpy, &e); while (e.type != MapNotify);
}
static void win_resize(uint32_t w, uint32_t h) { g_w = w; g_h = h; if (g_dpy) { XResizeWindow(g_dpy, g_xwin, w, h); win_pump(); } }
/* X11 has no window manager to ask in the test display: only Windows minimises. */
static int win_minimise(int on) { (void)on; return 0; }
static void win_size(uint32_t *w, uint32_t *h) {
    *w = g_w; *h = g_h;
    if (g_dpy) { XWindowAttributes a; XGetWindowAttributes(g_dpy, g_xwin, &a); *w = (uint32_t)a.width; *h = (uint32_t)a.height; }
}
static VkResult win_surface(VkInstance i, VkSurfaceKHR *s) {
    if (win_headless()) {
        VkHeadlessSurfaceCreateInfoEXT ci = {.sType = VK_STRUCTURE_TYPE_HEADLESS_SURFACE_CREATE_INFO_EXT};
        PFN_vkCreateHeadlessSurfaceEXT f = (PFN_vkCreateHeadlessSurfaceEXT)vkGetInstanceProcAddr(i, "vkCreateHeadlessSurfaceEXT");
        return f ? f(i, &ci, NULL, s) : VK_ERROR_EXTENSION_NOT_PRESENT;
    }
    VkXlibSurfaceCreateInfoKHR ci = {.sType = VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR, .dpy = g_dpy, .window = g_xwin};
    PFN_vkCreateXlibSurfaceKHR f = (PFN_vkCreateXlibSurfaceKHR)vkGetInstanceProcAddr(i, "vkCreateXlibSurfaceKHR");
    return f ? f(i, &ci, NULL, s) : VK_ERROR_EXTENSION_NOT_PRESENT;
}
static void win_close(void) { if (g_dpy) { XDestroyWindow(g_dpy, g_xwin); XCloseDisplay(g_dpy); } }
#endif
#endif
