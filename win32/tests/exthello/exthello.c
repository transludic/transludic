/* exthello: the test of out-of-tree builtin modules (doc/extern-builtins.md). It loads hello.dll
 * by name (LoadLibrary/GetProcAddress: its layout says `dynamic hello`), imports wsock32.dll
 * statically, and prints what they return. With win32/tests/exthello/hello and .../wsock32 configured:
 *   HelloAnswer 42
 *   HelloWrite 28 "hello from an extern builtin"
 *   WSAStartup 0
 *   WSAGetLastError 10050
 *   done
 * (winapi's own WSAStartup returns 0 too, its null network; 10091, WSASYSNOTREADY, with
 * THESEUS_NET=off.) No C runtime: kernel32 only. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

__declspec(dllimport) int __stdcall WSAStartup(unsigned short version, void *data);
__declspec(dllimport) int __stdcall WSAGetLastError(void);

static unsigned slen(const char *s) { unsigned n = 0; while (s[n]) n++; return n; }

static void say(const char *s) {
    DWORD n;
    WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), s, slen(s), &n, 0);
}

static void sayn(const char *s, int v) {
    char buf[16]; int i = 15; unsigned u = v < 0 ? -v : v;
    buf[i] = 0;
    do { buf[--i] = '0' + u % 10; u /= 10; } while (u);
    if (v < 0) buf[--i] = '-';
    say(s); say(buf + i); say("\n");
}

typedef unsigned (__stdcall *HelloAnswerFn)(void);
typedef unsigned (__stdcall *HelloWriteFn)(char *buf, unsigned size);

void start(void) {
    char buf[64], data[400];
    HMODULE h;
    HelloAnswerFn answer;
    HelloWriteFn write;

    h = LoadLibraryA("hello.dll");
    if (!h) say("LoadLibrary hello.dll: failed\n");
    answer = h ? (HelloAnswerFn)GetProcAddress(h, "HelloAnswer") : 0;
    write = h ? (HelloWriteFn)GetProcAddress(h, "HelloWrite") : 0;
    if (!answer) say("HelloAnswer: not found\n");
    else sayn("HelloAnswer ", answer());
    if (!write) {
        say("HelloWrite: not found\n");
    } else {
        unsigned n = write(buf, sizeof buf);
        sayn("HelloWrite ", n);
        say("  \""); say(buf); say("\"\n");
    }

    sayn("WSAStartup ", WSAStartup(0x101, data));
    sayn("WSAGetLastError ", WSAGetLastError());
    say("done\n");
    ExitProcess(0);
}
