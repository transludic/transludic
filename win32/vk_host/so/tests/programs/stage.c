/* A staging buffer filled with msvcrt's memcpy, as most programs do it. Expected: "ok", or the end of the
 * run with the line of issue 3571. Anything else: bytes written where the program didn't ask for them. */
#include "vt.h"
typedef void *(*Copy)(void *, const void *, size_t);
IMP void *WINAPI_ LoadLibraryA(const char *);
IMP void *WINAPI_ GetProcAddress(void *, const char *);
IMP void *WINAPI_ VirtualAlloc(void *, size_t, DWORD, DWORD);
static void test(void) {
    open_instance(0, NULL);
    open_device(NULL, 0, NULL);
    Copy copy = (Copy)GetProcAddress(LoadLibraryA("msvcrt.dll"), "memcpy");
    CHECK(copy != 0, "msvcrt's memcpy");
    Buf b = buffer(65536, VK_BUFFER_USAGE_TRANSFER_SRC_BIT, HOST_MEM);
    static const char data[] = "sixteen bytes...";
    uintptr_t low = (uint32_t)(uintptr_t)b.p;
    /* The program's own memory at the address the pointer is cut to, where that is free. */
    char *own = low < 0x30000000 ? VirtualAlloc((void *)(low & ~(uintptr_t)0xffff), 0x10000, 0x3000, 4) : 0;
    memset(b.p, 0, 16);
    copy(b.p, data, 16);
    uint32_t bad = 0;
    for (int i = 0; i < 16; i++) bad += ((volatile char *)b.p)[i] != data[i];
    CHECK(!bad, "copied into mapped memory: %u bytes wrong", bad);
    if (own) CHECK(!*(volatile char *)low, "the program's own memory at the cut address is untouched");
    drop(&b);
    close_all();
}
VT_MAIN(test)
