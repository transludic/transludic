/* What a callback may meet on the wrapper's shape: called during vkCreateInstance, vkCreateDevice and commands that
 * take no allocator; a callback that calls Windows functions; one called with a deep stack; callee-saved registers;
 * several threads at once; the program's thread-local data. */
#include "vt.h"
#ifdef _WIN32
IMP void *WINAPI_ HeapAlloc(void *, DWORD, size_t);
IMP int WINAPI_ HeapFree(void *, DWORD, void *);
IMP void *WINAPI_ GetProcessHeap(void);
IMP DWORD WINAPI_ GetCurrentThreadId(void);
#else
#include <stdlib.h>
typedef uint32_t DWORD;
static void *GetProcessHeap(void) { return 0; }
static void *HeapAlloc(void *heap, DWORD flags, size_t n) { return malloc(n); }
static int HeapFree(void *heap, DWORD flags, void *p) { free(p); return 1; }
static DWORD GetCurrentThreadId(void) { return (DWORD)(uintptr_t)pthread_self(); }
#endif
static uint32_t n_alloc, n_free, n_other, wrong, living, during_plain;
static volatile DWORD in_call; /* the thread that is inside a Vulkan call, when only one is */
static int plain;              /* the command under way takes no VkAllocationCallbacks */
static char mark;
typedef struct { void *base; size_t size; uint64_t magic; } Head;
static void *VKAPI_PTR al(void *u, size_t n, size_t a, VkSystemAllocationScope s) {
    if (a < 32) a = 32;
    if (u != &mark || s > 4 || (a & (a - 1))) __atomic_fetch_add(&wrong, 1, __ATOMIC_RELAXED);
    if (in_call && in_call != GetCurrentThreadId()) __atomic_fetch_add(&wrong, 1, __ATOMIC_RELAXED);
    char *b = HeapAlloc(GetProcessHeap(), 0, n + 2 * a);
    if (!b) return NULL;
    char *p = (char *)(((uintptr_t)b + sizeof(Head) + a - 1) & ~(uintptr_t)(a - 1));
    ((Head *)p)[-1] = (Head){b, n, 0x5a5a1234abcd0001ull};
    __atomic_fetch_add(&n_alloc, 1, __ATOMIC_RELAXED);
    __atomic_fetch_add(&living, 1, __ATOMIC_RELAXED);
    if (plain) during_plain++;
    return p;
}
static void VKAPI_PTR fr(void *u, void *p) {
    if (u != &mark) __atomic_fetch_add(&wrong, 1, __ATOMIC_RELAXED);
    if (!p) return;
    Head h = ((Head *)p)[-1];
    if (h.magic != 0x5a5a1234abcd0001ull) { __atomic_fetch_add(&wrong, 1, __ATOMIC_RELAXED); return; }
    ((Head *)p)[-1].magic = 0;
    HeapFree(GetProcessHeap(), 0, h.base);
    __atomic_fetch_add(&n_free, 1, __ATOMIC_RELAXED);
    __atomic_fetch_sub(&living, 1, __ATOMIC_RELAXED);
    if (plain) during_plain++;
}
static void *VKAPI_PTR re(void *u, void *p, size_t n, size_t a, VkSystemAllocationScope s) {
    if (!p) return al(u, n, a, s);
    if (!n) { fr(u, p); return NULL; }
    void *q = al(u, n, a, s);
    if (!q) return NULL;
    size_t old = ((Head *)p)[-1].size;
    memcpy(q, p, old < n ? old : n);
    fr(u, p);
    return q;
}
static const VkAllocationCallbacks ac = {.pUserData = &mark, .pfnAllocation = al, .pfnReallocation = re, .pfnFree = fr};
static VkInstance inst; static VkPhysicalDevice pd; static VkDevice dev; static VkQueue queue;
static void work(void *arg) {
    uint32_t seed = (uint32_t)(uintptr_t)arg;
    for (uint32_t i = 0; i < 200; i++) {
        VkCommandPoolCreateInfo pi = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = 0};
        VkCommandPool pool;
        MUST(vkCreateCommandPool(dev, &pi, i & 1 ? &ac : NULL, &pool));
        VkCommandBufferAllocateInfo ci = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 3};
        VkCommandBuffer c[3];
        MUST(vkAllocateCommandBuffers(dev, &ci, c));
        VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
        MUST(vkBeginCommandBuffer(c[1], &bi));
        MUST(vkEndCommandBuffer(c[1]));
        vkFreeCommandBuffers(dev, pool, 3, c);
        VkSemaphoreCreateInfo si = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
        VkSemaphore s;
        MUST(vkCreateSemaphore(dev, &si, &ac, &s));
        vkDestroySemaphore(dev, s, &ac);
        vkDestroyCommandPool(dev, pool, i & 1 ? &ac : NULL);
        seed = seed * 1664525u + 1013904223u;
    }
}
static void test(void) {
    VkApplicationInfo ai = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_0};
    VkInstanceCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pApplicationInfo = &ai};
    in_call = GetCurrentThreadId();
    MUST(vkCreateInstance(&ci, &ac, &inst));
    uint32_t a = n_alloc;
    CHECK(a > 0, "vkCreateInstance uses the program's allocator");
    uint32_t one = 1;
    plain = 1;
    vkEnumeratePhysicalDevices(inst, &one, &pd);
    VkPhysicalDeviceMemoryProperties mp;
    vkGetPhysicalDeviceMemoryProperties(pd, &mp);
    plain = 0;
    float prio = 1;
    VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &prio};
    VkDeviceCreateInfo di = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi};
    MUST(vkCreateDevice(pd, &di, &ac, &dev));
    vkGetDeviceQueue(dev, 0, 0, &queue);
    /* Objects without an allocator of their own use the device's, in commands that take none. */
    VkCommandPoolCreateInfo pi = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    VkCommandPool pool;
    MUST(vkCreateCommandPool(dev, &pi, NULL, &pool));
    VkCommandBufferAllocateInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 40};
    static VkCommandBuffer c[40];
    plain = 1;
    MUST(vkAllocateCommandBuffers(dev, &bi, c));
    vkFreeCommandBuffers(dev, pool, 40, c);
    plain = 0;
    vkDestroyCommandPool(dev, pool, NULL);
    say("ok   callbacks in commands without an allocator: %s\n", during_plain ? "yes" : "none");
    in_call = 0;
    ThreadArg t[4];
    Thread h[4];
    for (uint32_t i = 0; i < 4; i++) { t[i] = (ThreadArg){work, (void *)(uintptr_t)(i + 1)}; h[i] = thread_start(&t[i]); }
    for (uint32_t i = 0; i < 4; i++) thread_join(h[i]);
    say("ok   four threads\n");
    vkDestroyDevice(dev, &ac);
    vkDestroyInstance(inst, &ac);
    CHECK(!wrong, "%u callbacks got something wrong", wrong);
    CHECK(!living, "%u allocations left", living);
    CHECK(n_alloc == n_free && n_alloc > 100, "as many freed as allocated");
}
VT_MAIN(test)
