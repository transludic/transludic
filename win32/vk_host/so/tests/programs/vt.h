/* vt.h: the little that the Vulkan test programs (ticket 3490) need besides Vulkan itself.
 * One C source builds as a native Linux program (the source of the expected output) and as
 * 64-bit and 32-bit Windows programs without a C runtime (see build.sh). Output goes through
 * say(), so all three print the same bytes. Rules for a test program:
 *   - call Vulkan as V(vkFoo)(...): that notes the function as called; the runner adds the
 *     programs' notes up and fails if one of DOOM's 96 functions (doom96.inc) was never called;
 *   - CHECK() what the specification promises; say() what depends on the driver, and only
 *     values that repeat from run to run. */
#ifndef VT_H
#define VT_H
#include <stdarg.h>
#include <stddef.h>
#include <stdint.h>
#include <vulkan/vulkan_core.h>

/* ---- platform ---- */
#ifdef _WIN32
#define WINAPI_ __stdcall
#define IMP __declspec(dllimport)
typedef void *HANDLE;
typedef void *HWND;
typedef void *HINSTANCE;
typedef void *HMONITOR;
typedef unsigned long DWORD;
typedef const uint16_t *LPCWSTR;
typedef struct SECURITY_ATTRIBUTES SECURITY_ATTRIBUTES;
#include <vulkan/vulkan_win32.h>
IMP HANDLE WINAPI_ GetStdHandle(DWORD);
IMP int WINAPI_ WriteFile(HANDLE, const void *, DWORD, DWORD *, void *);
IMP __declspec(noreturn) void WINAPI_ ExitProcess(unsigned);
IMP HANDLE WINAPI_ CreateThread(void *, size_t, DWORD(WINAPI_ *)(void *), void *, DWORD, DWORD *);
IMP DWORD WINAPI_ WaitForSingleObject(HANDLE, DWORD);
IMP int WINAPI_ CloseHandle(HANDLE);
IMP void WINAPI_ Sleep(DWORD);
int _fltused = 1;
/* The compiler emits calls to these. */
void *memset(void *d, int c, size_t n) { volatile char *p = d; while (n--) *p++ = (char)c; return d; }
void *memcpy(void *d, const void *s, size_t n) { volatile char *p = d; const char *q = s; while (n--) *p++ = *q++; return d; }
static void out(const char *s, unsigned n) { DWORD w; WriteFile(GetStdHandle((DWORD)-11), s, n, &w, 0); }
static void vt_sleep(unsigned ms) { Sleep(ms); }
typedef HANDLE Thread;
typedef struct { void (*f)(void *); void *arg; } ThreadArg;
static DWORD WINAPI_ thread_main(void *p) { ThreadArg *a = p; a->f(a->arg); return 0; }
static Thread thread_start(ThreadArg *a) { return CreateThread(0, 0, thread_main, a, 0, 0); }
static void thread_join(Thread t) { WaitForSingleObject(t, (DWORD)-1); CloseHandle(t); }
#else
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
static void out(const char *s, unsigned n) { while (n) { ssize_t w = write(1, s, n); if (w <= 0) return; s += w; n -= (unsigned)w; } }
static void vt_sleep(unsigned ms) { usleep(ms * 1000); }
typedef pthread_t Thread;
typedef struct { void (*f)(void *); void *arg; } ThreadArg;
static void *thread_main(void *p) { ThreadArg *a = p; a->f(a->arg); return 0; }
static Thread thread_start(ThreadArg *a) { pthread_t t; if (pthread_create(&t, 0, thread_main, a)) abort(); return t; }
static void thread_join(Thread t) { pthread_join(t, 0); }
#endif

/* ---- output: %s %d %u %x (32 bits) %X (64 bits, hex) ---- */
static char vt_line[2048];
static void vsay(const char *f, va_list a) {
    unsigned n = 0;
#define PUT(c) do { if (n < sizeof vt_line) vt_line[n++] = (char)(c); } while (0)
    for (; *f; f++) {
        if (*f != '%') { PUT(*f); continue; }
        char t[24];
        int k = 0;
        switch (*++f) {
        case 's': for (const char *s = va_arg(a, const char *); *s; s++) PUT(*s); break;
        case 'd': case 'u': {
            unsigned v = va_arg(a, unsigned);
            if (*f == 'd' && (int)v < 0) { PUT('-'); v = 0u - v; }
            do t[k++] = (char)('0' + v % 10); while (v /= 10);
            while (k) PUT(t[--k]);
            break; }
        case 'x': case 'X': {
            uint64_t v = *f == 'X' ? va_arg(a, uint64_t) : va_arg(a, unsigned);
            do t[k++] = "0123456789abcdef"[v & 15]; while (v >>= 4);
            while (k) PUT(t[--k]);
            break; }
        default: PUT('%'); break;
        }
    }
    out(vt_line, n);
}
static void say(const char *f, ...) { va_list a; va_start(a, f); vsay(f, a); va_end(a); }

static int vt_failed;
static void done(void);
#define CHECK(cond, ...) do { int c_ = !!(cond); if (!c_) vt_failed++; say(c_ ? "ok   " : "FAIL "); say(__VA_ARGS__); say("\n"); } while (0)
/* A call that must succeed for the rest to make sense. */
#define MUST(x) do { VkResult r_ = (x); if (r_) { say("FAIL %s = %d, stopping\n", #x, (int)r_); vt_failed++; done(); } } while (0)

/* ---- which of the 96 were called ---- */
enum {
#define X(f) U_##f,
#include "doom96.inc"
#undef X
    U_COUNT
};
static const char *const vt_names[] = {
#define X(f) #f,
#include "doom96.inc"
#undef X
};
static volatile unsigned char vt_used[U_COUNT];
#define V(f) (vt_used[U_##f] = 1, f)

static void done(void) {
    for (unsigned i = 0; i < U_COUNT; i++)
        if (vt_used[i]) say("called %s\n", vt_names[i]);
    say("%s, %d failed\n", vt_failed ? "FAILED" : "PASSED", vt_failed);
#ifdef _WIN32
    ExitProcess(vt_failed ? 1 : 0);
#else
    _exit(vt_failed ? 1 : 0);
#endif
}
#ifdef _WIN32
#define VT_MAIN(t) void start(void) { t(); done(); }
#else
#define VT_MAIN(t) int main(void) { t(); done(); return 1; }
#endif

/* An address nothing may read: for pointers the specification says are ignored. */
#define GARBAGE ((void *)(uintptr_t)0xdeadbee8u)
#define COUNT(a) ((uint32_t)(sizeof(a) / sizeof *(a)))

static int streq(const char *a, const char *b) { while (*a && *a == *b) a++, b++; return *a == *b; }

/* FNV-1a, to compare large results in one line. */
static uint32_t hash(const void *p, uint32_t n) {
    const uint8_t *b = p;
    uint32_t h = 2166136261u;
    while (n--) h = (h ^ *b++) * 16777619u;
    return h;
}

/* ---- the usual Vulkan start ---- */
static VkInstance g_inst;
static VkPhysicalDevice g_pd;
static VkDevice g_dev;
static VkQueue g_queue;
static uint32_t g_fam;
static VkCommandPool g_pool;
static VkPhysicalDeviceMemoryProperties g_mp;
static VkPhysicalDeviceFeatures g_have; /* what the device offers */

/* Instance and first device, as DOOM does it: Vulkan 1.0, the first card in the list. */
static void open_instance(uint32_t next, const char *const *ext) {
    VkApplicationInfo ai = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .pApplicationName = "vt", .apiVersion = VK_MAKE_VERSION(1, 0, 11)};
    VkInstanceCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &ai,
        .enabledExtensionCount = next, .ppEnabledExtensionNames = ext};
    MUST(V(vkCreateInstance)(&ci, NULL, &g_inst));
    VkPhysicalDevice pds[8];
    uint32_t n = COUNT(pds);
    VkResult r = V(vkEnumeratePhysicalDevices)(g_inst, &n, pds);
    if ((r && r != VK_INCOMPLETE) || !n) { say("FAIL no device (%d)\n", (int)r); vt_failed++; done(); }
    g_pd = pds[0];
}

static void open_device(const VkPhysicalDeviceFeatures *want, uint32_t next, const char *const *ext) {
    VkQueueFamilyProperties q[16];
    uint32_t n = COUNT(q);
    V(vkGetPhysicalDeviceQueueFamilyProperties)(g_pd, &n, q);
    const VkQueueFlags need = VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT;
    for (g_fam = 0; g_fam < n && (q[g_fam].queueFlags & need) != need; g_fam++) {}
    if (g_fam == n) { say("FAIL no graphics and compute queue\n"); vt_failed++; done(); }
    V(vkGetPhysicalDeviceMemoryProperties)(g_pd, &g_mp);
    V(vkGetPhysicalDeviceFeatures)(g_pd, &g_have);
    float prio = 1;
    VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = g_fam, .queueCount = 1, .pQueuePriorities = &prio};
    VkDeviceCreateInfo di = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi,
        .enabledExtensionCount = next, .ppEnabledExtensionNames = ext, .pEnabledFeatures = want};
    MUST(V(vkCreateDevice)(g_pd, &di, NULL, &g_dev));
    V(vkGetDeviceQueue)(g_dev, g_fam, 0, &g_queue);
    VkCommandPoolCreateInfo pi = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = g_fam};
    MUST(V(vkCreateCommandPool)(g_dev, &pi, NULL, &g_pool));
}

static void close_all(void) {
    MUST(V(vkDeviceWaitIdle)(g_dev));
    V(vkDestroyCommandPool)(g_dev, g_pool, NULL);
    V(vkDestroyDevice)(g_dev, NULL);
    V(vkDestroyInstance)(g_inst, NULL);
}

/* First memory type in bits with all of want, else ~0. */
static uint32_t memtype(uint32_t bits, VkMemoryPropertyFlags want) {
    for (uint32_t t = 0; t < g_mp.memoryTypeCount; t++)
        if ((bits & (1u << t)) && (g_mp.memoryTypes[t].propertyFlags & want) == want) return t;
    return ~0u;
}
#define HOST_MEM (VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT)

static VkDeviceMemory allocate(VkMemoryRequirements mr, VkMemoryPropertyFlags want) {
    VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size, .memoryTypeIndex = memtype(mr.memoryTypeBits, want)};
    if (ai.memoryTypeIndex == ~0u) { say("FAIL no memory type %x in %x\n", (unsigned)want, mr.memoryTypeBits); vt_failed++; done(); }
    VkDeviceMemory m;
    MUST(V(vkAllocateMemory)(g_dev, &ai, NULL, &m));
    return m;
}

typedef struct { VkBuffer b; VkDeviceMemory m; void *p; } Buf;
/* A buffer with its own memory; mapped for good when want has HOST_VISIBLE. */
static Buf buffer(VkDeviceSize size, VkBufferUsageFlags use, VkMemoryPropertyFlags want) {
    Buf r = {0};
    /* Exclusive sharing: the queue family list is ignored. */
    VkBufferCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = size, .usage = use, .pQueueFamilyIndices = GARBAGE};
    MUST(V(vkCreateBuffer)(g_dev, &ci, NULL, &r.b));
    VkMemoryRequirements mr;
    V(vkGetBufferMemoryRequirements)(g_dev, r.b, &mr);
    r.m = allocate(mr, want);
    MUST(V(vkBindBufferMemory)(g_dev, r.b, r.m, 0));
    if (want & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT) MUST(V(vkMapMemory)(g_dev, r.m, 0, VK_WHOLE_SIZE, 0, &r.p));
    return r;
}
static void drop(Buf *b) {
    if (b->p) V(vkUnmapMemory)(g_dev, b->m);
    V(vkDestroyBuffer)(g_dev, b->b, NULL);
    V(vkFreeMemory)(g_dev, b->m, NULL);
}

static VkCommandBuffer cmd_begin(VkCommandPool pool) {
    VkCommandBuffer c;
    VkCommandBufferAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 1};
    MUST(V(vkAllocateCommandBuffers)(g_dev, &ai, &c));
    /* A primary command buffer: the inheritance information is ignored. */
    VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, .pInheritanceInfo = GARBAGE};
    MUST(V(vkBeginCommandBuffer)(c, &bi));
    return c;
}
/* Ends, submits, waits, frees. */
static void cmd_run(VkCommandPool pool, VkCommandBuffer c) {
    MUST(V(vkEndCommandBuffer)(c));
    VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &c};
    MUST(V(vkQueueSubmit)(g_queue, 1, &si, VK_NULL_HANDLE));
    MUST(V(vkQueueWaitIdle)(g_queue));
    V(vkFreeCommandBuffers)(g_dev, pool, 1, &c);
}
static void barrier(VkCommandBuffer c, VkPipelineStageFlags from, VkPipelineStageFlags to, VkAccessFlags src, VkAccessFlags dst) {
    VkMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER, .srcAccessMask = src, .dstAccessMask = dst};
    V(vkCmdPipelineBarrier)(c, from, to, 0, 1, &b, 0, NULL, 0, NULL);
}
static VkShaderModule shader(const uint32_t *code, size_t bytes) {
    VkShaderModuleCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO, .codeSize = bytes, .pCode = code};
    VkShaderModule m;
    MUST(V(vkCreateShaderModule)(g_dev, &ci, NULL, &m));
    return m;
}
#endif
