/* user32_clip_release.c: where the cursor is after ClipCursor lets it go and a button without
 * motion follows; which messages PeekMessage's PM_QS masks take; the
 * clip when another program's window comes to the front; the order a posted broadcast
 * reaches windows in and what a sent one stores. Run with
 * tools/wine_probe.py --display (PROBE_LIBS=user32 PROBE_DLLS=user32). */
#include <stdio.h>
#include <windows.h>

static HWND win;

static void pos(const char *what)
{
    POINT p = {-1, -1};
    BOOL r = GetCursorPos(&p);
    printf("  %s: %d (%ld,%ld)\n", what, r, p.x, p.y);
}

static void clip(int l, int t, int r, int b)
{
    RECT c;
    BOOL ok;
    SetRect(&c, l, t, r, b);
    ok = ClipCursor(&c);
    if (!ok) printf("  clip failed\n");
}

static void drain(int show)
{
    MSG m;
    int n = 0;
    ValidateRect(win, NULL);
    while (n++ < 1000 && PeekMessageA(&m, 0, 0, 0, PM_REMOVE))
        if (show && m.message >= WM_MOUSEFIRST && m.message <= WM_MOUSELAST)
            printf("  msg %#x pt (%ld,%ld) lParam (%d,%d)\n", m.message, m.pt.x, m.pt.y,
                   (short)LOWORD(m.lParam), (short)HIWORD(m.lParam));
}

static void click(void)
{
    drain(0);
    mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
    mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
    drain(1);
    pos("after the click");
}

static void begin(const char *name)
{
    printf("%s\n", name);
    ClipCursor(NULL);
    SetCursorPos(300, 300);
    drain(0);
}

static LRESULT CALLBACK proc(HWND h, UINT m, WPARAM w, LPARAM l)
{
    if (m == WM_APP + 1 || m == 0xc123 || m == WM_SETTINGCHANGE) return 0x77;
    return DefWindowProcA(h, m, w, l);
}

static void masks(void)
{
    static const struct { const char *name; UINT bits; } qs[] = {
        {"QS_HOTKEY", QS_HOTKEY}, {"QS_ALLPOSTMESSAGE", QS_ALLPOSTMESSAGE},
        {"QS_POSTMESSAGE", QS_POSTMESSAGE}, {"QS_TIMER", QS_TIMER}, {"QS_PAINT", QS_PAINT},
        {"QS_SENDMESSAGE", QS_SENDMESSAGE}, {"QS_KEY", QS_KEY},
        {"QS_POSTMESSAGE|QS_HOTKEY", QS_POSTMESSAGE | QS_HOTKEY},
    };
    MSG m;
    BOOL r;
    int i;
    for (i = 0; i < sizeof(qs) / sizeof(qs[0]); i++)
    {
        drain(0);
        PostMessageA(win, WM_APP + 1, 5, 6);
        m.message = 0xdead;
        r = PeekMessageA(&m, 0, 0, 0, PM_REMOVE | (qs[i].bits << 16));
        printf("  posted, mask %s: %d", qs[i].name, r);
        if (r) printf(" msg %#x", m.message);
        printf("\n");
        drain(0);
        PostQuitMessage(3);
        m.message = 0xdead;
        r = PeekMessageA(&m, 0, 0, 0, PM_REMOVE | (qs[i].bits << 16));
        printf("  quit, mask %s: %d", qs[i].name, r);
        if (r) printf(" msg %#x", m.message);
        printf("\n");
        PeekMessageA(&m, 0, 0, 0, PM_REMOVE);
        drain(0);
        PostMessageA(win, WM_HOTKEY, 1, 2);
        r = PeekMessageA(&m, 0, 0, 0, PM_REMOVE | (qs[i].bits << 16));
        printf("  posted WM_HOTKEY, mask %s: %d", qs[i].name, r);
        if (r) printf(" msg %#x", m.message);
        printf("\n");
    }
    drain(0);
}

static void broadcast(HWND *h, int n, const char *what)
{
    MSG m;
    int i;
    BOOL r;
    drain(0);
    r = PostMessageA(HWND_BROADCAST, 0xc123, 1, 2);
    printf("  %s: post %d, order", what, r);
    while (PeekMessageA(&m, 0, 0xc123, 0xc123, PM_REMOVE))
        for (i = 0; i < n; i++) if (h[i] == m.hwnd) printf(" %c", 'A' + i);
    printf("\n");
}

static void clip_now(const char *what)
{
    RECT c = {0};
    BOOL r = GetClipCursor(&c);
    printf("  %s: %d (%ld,%ld)-(%ld,%ld)\n", what, r, c.left, c.top, c.right, c.bottom);
}

/* The other program: a window of its own in the foreground for a second. */
static int other(HINSTANCE inst)
{
    HWND h = CreateWindowExA(WS_EX_TOPMOST, "probe", "other", WS_POPUP | WS_VISIBLE, 10, 10, 50, 50, 0, 0, inst, 0);
    DWORD end;
    MSG m;
    ValidateRect(h, NULL);
    SetForegroundWindow(h);
    end = GetTickCount() + 1000;
    while ((LONG)(end - GetTickCount()) > 0)
    {
        while (PeekMessageA(&m, 0, 0, 0, PM_REMOVE)) { ValidateRect(h, NULL); DispatchMessageA(&m); }
        Sleep(10);
    }
    DestroyWindow(h);
    return 0;
}

static void wait_ms(DWORD ms)
{
    DWORD end = GetTickCount() + ms;
    MSG m;
    int n = 0;
    while ((LONG)(end - GetTickCount()) > 0 && n++ < 10000)
    {
        while (PeekMessageA(&m, 0, 0, 0, PM_REMOVE) && n++ < 10000) { ValidateRect(win, NULL); DispatchMessageA(&m); }
        Sleep(10);
    }
}

static void foreground(void)
{
    char path[MAX_PATH], cmd[MAX_PATH + 20];
    STARTUPINFOA si = {sizeof(si)};
    PROCESS_INFORMATION pi;
    HWND second;
    HWND fg;
    SetForegroundWindow(win);
    wait_ms(100);
    clip(100, 100, 200, 200);
    clip_now("clipped");
    /* another window of this thread becomes active */
    second = CreateWindowExA(0, "probe", "second", WS_POPUP | WS_VISIBLE, 0, 0, 50, 50, 0, 0, GetModuleHandleA(NULL), 0);
    SetForegroundWindow(second);
    ValidateRect(second, NULL);
    clip_now("own second window active");
    DestroyWindow(second);
    SetForegroundWindow(win);
    wait_ms(100);
    clip(100, 100, 200, 200);
    GetModuleFileNameA(NULL, path, sizeof(path));
    sprintf(cmd, "\"%s\" other", path);
    if (!CreateProcessA(NULL, cmd, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi)) { printf("  no process\n"); return; }
    wait_ms(700);
    fg = GetForegroundWindow();
    printf("  other program in front: %d\n", fg != win);
    clip_now("while it is");
    WaitForSingleObject(pi.hProcess, 10000);
    SetForegroundWindow(win);
    wait_ms(200);
    fg = GetForegroundWindow();
    printf("  back in front: %d\n", fg == win);
    clip_now("then");
    SetCursorPos(300, 300);
    pos("SetCursorPos(300,300)");
    ClipCursor(NULL);
}

int main(int argc, char **argv)
{
    WNDCLASSA wc = {0};
    HWND h[3];
    DWORD_PTR res;
    LRESULT r;
    wc.lpfnWndProc = proc;
    wc.hInstance = GetModuleHandleA(NULL);
    wc.lpszClassName = "probe";
    RegisterClassA(&wc);
    if (argc > 1) return other(wc.hInstance);
    win = CreateWindowExA(WS_EX_TOPMOST, "probe", "w", WS_POPUP | WS_VISIBLE, 0, 0, 600, 440, 0, 0, wc.hInstance, 0);
    SetForegroundWindow(win);
    drain(0);

    begin("clip, relative motion past it, NULL, click, motion");
    clip(100, 100, 200, 200);
    mouse_event(MOUSEEVENTF_MOVE, 50, 0, 0, 0);
    pos("moved");
    ClipCursor(NULL);
    click();
    mouse_event(MOUSEEVENTF_MOVE, 1, 0, 0, 0);
    pos("moved by 1 at most");

    begin("clip, absolute motion past it, NULL, click");
    clip(100, 100, 200, 200);
    mouse_event(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, 32768, 100, 0, 0);
    pos("moved");
    ClipCursor(NULL);
    click();

    begin("clip, SetCursorPos past it, NULL, click");
    clip(100, 100, 200, 200);
    SetCursorPos(350, 20);
    pos("set");
    ClipCursor(NULL);
    click();

    printf("masks\n");
    masks();

    printf("broadcast\n");
    h[0] = CreateWindowExA(0, "probe", "a", WS_POPUP, 0, 0, 10, 10, 0, 0, wc.hInstance, 0);
    h[1] = CreateWindowExA(0, "probe", "b", WS_POPUP, 0, 0, 10, 10, 0, 0, wc.hInstance, 0);
    h[2] = CreateWindowExA(0, "probe", "c", WS_POPUP, 0, 0, 10, 10, 0, 0, wc.hInstance, 0);
    broadcast(h, 3, "as created");
    SetWindowPos(h[0], HWND_TOP, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    broadcast(h, 3, "a on top");
    SetWindowPos(h[2], HWND_BOTTOM, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
    broadcast(h, 3, "c at the bottom");
    res = 0xdeadbeef;
    r = SendMessageTimeoutA(HWND_BROADCAST, 0xc123, 0, 0, SMTO_NORMAL, 1000, &res);
    printf("  send 0xc123: %d result %#x\n", (int)r, (unsigned)res);
    res = 0xdeadbeef;
    r = SendMessageTimeoutA(HWND_BROADCAST, WM_APP + 1, 0, 0, SMTO_NORMAL, 1000, &res);
    printf("  send WM_APP+1: %d result %#x\n", (int)r, (unsigned)res);
    printf("foreground\n");
    fflush(stdout);
    foreground();
    return 0;
}
