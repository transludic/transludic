/* What must be refused, with the error the specification names; what must be tolerated; and the
 * callbacks. A layer that differs on purpose (a missing feature it lets through) shows up here
 * as a changed line, which its expected output must then name. */
#include "vt.h"
static const char *const no_ext[] = {"VK_VT_no_such_extension"};

static VkResult try_instance(uint32_t nl, const char *const *l, uint32_t ne, const char *const *e, const void *next) {
    VkApplicationInfo ai = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_0};
    VkInstanceCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pNext = next, .pApplicationInfo = &ai, .enabledLayerCount = nl, .ppEnabledLayerNames = l, .enabledExtensionCount = ne, .ppEnabledExtensionNames = e};
    VkInstance i = NULL;
    VkResult r = V(vkCreateInstance)(&ci, NULL, &i);
    if (!r) V(vkDestroyInstance)(i, NULL);
    return r;
}
static VkResult try_device(const VkPhysicalDeviceFeatures *f, uint32_t ne, const char *const *e) {
    float prio = 1;
    VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = g_fam, .queueCount = 1, .pQueuePriorities = &prio};
    VkDeviceCreateInfo di = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi, .enabledExtensionCount = ne, .ppEnabledExtensionNames = e, .pEnabledFeatures = f};
    VkDevice d = NULL;
    VkResult r = V(vkCreateDevice)(g_pd, &di, NULL, &d);
    if (!r) V(vkDestroyDevice)(d, NULL);
    return r;
}

/* The program's allocator: a bump arena that gives nothing back. A driver may use it or not. */
static char arena[1 << 22];
static uint32_t arena_at;
static void *VKAPI_PTR al(void *u, size_t n, size_t a, VkSystemAllocationScope s) {
    (void)s;
    uint32_t at = __atomic_fetch_add(&arena_at, (uint32_t)(n + a + 16), __ATOMIC_RELAXED);
    if (u != arena || at + n + a + 16 > sizeof arena) return NULL;
    char *p = (char *)(((uintptr_t)arena + at + 16 + a - 1) & ~(uintptr_t)(a - 1));
    *(uint32_t *)(p - 8) = (uint32_t)n;
    return p;
}
static void VKAPI_PTR fr(void *u, void *p) { (void)u; (void)p; }
static void *VKAPI_PTR re(void *u, void *p, size_t n, size_t a, VkSystemAllocationScope s) {
    if (!n) return NULL;
    char *q = al(u, n, a, s);
    if (p && q) { uint32_t old = *(uint32_t *)((char *)p - 8); memcpy(q, p, old < n ? old : n); }
    return q;
}

static uint32_t told, told_wrong;
static VkBool32 VKAPI_PTR message(VkDebugUtilsMessageSeverityFlagBitsEXT s, VkDebugUtilsMessageTypeFlagsEXT t, const VkDebugUtilsMessengerCallbackDataEXT *d, void *u) {
    (void)t;
    if (u != &told) { told_wrong++; return VK_FALSE; }
    if (d->pMessageIdName && streq(d->pMessageIdName, "vt-id")) {
        told++;
        told_wrong += s != VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT || !streq(d->pMessage, "hello from vt") || d->messageIdNumber != 77 ||
                      d->objectCount != 1 || d->pObjects[0].objectHandle != 0x123456789abcull || !streq(d->pObjects[0].pObjectName, "thing");
    }
    return VK_FALSE;
}

static void test(void) {
    VkResult r = try_instance(1, no_ext, 0, NULL, NULL);
    CHECK(r == VK_ERROR_LAYER_NOT_PRESENT, "unknown layer: %d", (int)r);
    r = try_instance(0, NULL, 1, no_ext, NULL);
    CHECK(r == VK_ERROR_EXTENSION_NOT_PRESENT, "unknown instance extension: %d", (int)r);
    /* "pNext chains": structures of an unknown type are skipped. Not one the layers may know. */
    VkBaseInStructure unknown = {.sType = (VkStructureType)0x7f123456};
    CHECK(!try_instance(0, NULL, 0, NULL, &unknown), "unknown structure in the instance's chain is skipped");

    open_instance(0, NULL);
    open_device(NULL, 0, NULL);
    r = try_device(NULL, 1, no_ext);
    CHECK(r == VK_ERROR_EXTENSION_NOT_PRESENT, "unknown device extension: %d", (int)r);
    /* Each feature the device lacks, by its place in VkPhysicalDeviceFeatures. */
    const VkBool32 *have = (const VkBool32 *)&g_have;
    uint32_t missing = 0;
    for (uint32_t i = 0; i < sizeof g_have / 4; i++) {
        if (have[i]) continue;
        VkPhysicalDeviceFeatures want = {0};
        ((VkBool32 *)&want)[i] = VK_TRUE;
        r = try_device(&want, 0, NULL);
        CHECK(r == VK_ERROR_FEATURE_NOT_PRESENT, "missing feature %u requested: %d", i, (int)r);
        missing++;
    }
    say("%u features missing\n", missing);
    CHECK(!try_device(&g_have, 0, NULL), "all features the device has, requested together");

    /* Lists that don't fit: VK_INCOMPLETE and as many as fit. */
    uint32_t n = 0;
    MUST(V(vkEnumerateDeviceExtensionProperties)(g_pd, NULL, &n, NULL));
    static VkExtensionProperties e[4];
    memset(e, 0x55, sizeof e);
    n = 2;
    r = V(vkEnumerateDeviceExtensionProperties)(g_pd, NULL, &n, e);
    CHECK(r == VK_INCOMPLETE && n == 2 && ((uint8_t *)&e[2])[0] == 0x55, "two of the extensions: %d, %u written", (int)r, n);
    r = V(vkEnumerateDeviceExtensionProperties)(g_pd, "VK_LAYER_VT_none", &n, NULL);
    CHECK(r == VK_ERROR_LAYER_NOT_PRESENT || r == VK_SUCCESS, "extensions of an unknown layer: no crash"); /* device layers are gone: either is seen */

    /* Function lookup, by the table under vkGetInstanceProcAddr. */
    CHECK(!vkGetInstanceProcAddr(NULL, "vkNoSuchFunction") && !vkGetInstanceProcAddr(NULL, "vkCreateDevice"), "without an instance only global functions");
    CHECK(vkGetInstanceProcAddr(NULL, "vkCreateInstance") != NULL, "vkCreateInstance is global");
    CHECK(!vkGetInstanceProcAddr(g_inst, "vkNoSuchFunction") && !vkGetDeviceProcAddr(g_dev, "vkNoSuchFunction"), "unknown functions are NULL");
    CHECK(!vkGetDeviceProcAddr(g_dev, "vkDestroyInstance"), "an instance function is NULL from the device");
    CHECK(!vkGetDeviceProcAddr(g_dev, "vkQueuePresentKHR"), "a function of an extension that isn't enabled is NULL");
    PFN_vkGetDeviceQueue gq = (PFN_vkGetDeviceQueue)vkGetDeviceProcAddr(g_dev, "vkGetDeviceQueue");
    VkQueue q = NULL;
    if (gq) gq(g_dev, g_fam, 0, &q);
    CHECK(q == g_queue, "a function looked up works: same queue handle");

    VkImageFormatProperties ip;
    r = vkGetPhysicalDeviceImageFormatProperties(g_pd, VK_FORMAT_BC1_RGB_UNORM_BLOCK, VK_IMAGE_TYPE_2D, VK_IMAGE_TILING_OPTIMAL, VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT, 0, &ip);
    CHECK(r == VK_ERROR_FORMAT_NOT_SUPPORTED, "a compressed depth target: %d", (int)r);

    /* An unknown structure in a chain that is otherwise used; destroying nothing; own allocator. */
    VkBufferCreateInfo bi = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .pNext = &unknown, .size = 256, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT};
    VkBuffer b = VK_NULL_HANDLE;
    CHECK(!V(vkCreateBuffer)(g_dev, &bi, NULL, &b) && b, "unknown structure in a buffer's chain is skipped");
    V(vkDestroyBuffer)(g_dev, b, NULL);
    V(vkDestroyBuffer)(g_dev, VK_NULL_HANDLE, NULL);
    V(vkFreeMemory)(g_dev, VK_NULL_HANDLE, NULL);
    V(vkDestroyPipeline)(g_dev, VK_NULL_HANDLE, NULL);
    V(vkDestroyDevice)(NULL, NULL);
    V(vkDestroyInstance)(NULL, NULL);
    say("ok   destroying nothing\n");
    VkAllocationCallbacks ac = {.pUserData = arena, .pfnAllocation = al, .pfnReallocation = re, .pfnFree = fr};
    bi.pNext = NULL;
    CHECK(!V(vkCreateBuffer)(g_dev, &bi, &ac, &b), "a buffer with the program's allocator");
    V(vkDestroyBuffer)(g_dev, b, &ac);
    close_all();

    /* A debug messenger: the program's function is called back on this thread, during the call. */
    static const char *const du[] = {VK_EXT_DEBUG_UTILS_EXTENSION_NAME};
    open_instance(1, du);
    PFN_vkCreateDebugUtilsMessengerEXT cr = (PFN_vkCreateDebugUtilsMessengerEXT)vkGetInstanceProcAddr(g_inst, "vkCreateDebugUtilsMessengerEXT");
    PFN_vkDestroyDebugUtilsMessengerEXT de = (PFN_vkDestroyDebugUtilsMessengerEXT)vkGetInstanceProcAddr(g_inst, "vkDestroyDebugUtilsMessengerEXT");
    PFN_vkSubmitDebugUtilsMessageEXT su = (PFN_vkSubmitDebugUtilsMessageEXT)vkGetInstanceProcAddr(g_inst, "vkSubmitDebugUtilsMessageEXT");
    CHECK(cr && de && su, "the debug functions are found");
    if (cr && de && su) {
        VkDebugUtilsMessengerCreateInfoEXT mi = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT, .messageSeverity = VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT,
            .messageType = VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, .pfnUserCallback = message, .pUserData = &told};
        VkDebugUtilsMessengerEXT m;
        MUST(cr(g_inst, &mi, NULL, &m));
        VkDebugUtilsObjectNameInfoEXT on = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_NAME_INFO_EXT, .objectType = VK_OBJECT_TYPE_UNKNOWN, .objectHandle = 0x123456789abcull, .pObjectName = "thing"};
        VkDebugUtilsMessengerCallbackDataEXT cd = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CALLBACK_DATA_EXT, .pMessageIdName = "vt-id", .messageIdNumber = 77, .pMessage = "hello from vt", .objectCount = 1, .pObjects = &on};
        su(g_inst, VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT, VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, &cd);
        su(g_inst, VK_DEBUG_UTILS_MESSAGE_SEVERITY_INFO_BIT_EXT, VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, &cd); /* below what was asked for */
        CHECK(told == 1 && !told_wrong, "one message arrives, unchanged: %u, %u wrong", told, told_wrong);
        de(g_inst, m, NULL);
    }
    V(vkDestroyInstance)(g_inst, NULL);
}
VT_MAIN(test)
