/* All that a driver, the loader or a layer gives to the program's functions, in the hands of Windows functions: every
 * string and structure of VkDebugUtilsMessengerCallbackDataEXT (labels, objects, the chain), both strings of
 * VK_EXT_debug_report, VkDeviceMemoryReportCallbackDataEXT; from the program's own submissions too, on several threads
 * at once. The specification: "Debugging", "VK_EXT_device_memory_report". What the program reads by itself is right; a
 * Windows function has to see the same. */
#include "vt.h"
#ifdef _WIN32
IMP void *WINAPI_ LoadLibraryA(const char *);
IMP void *WINAPI_ GetProcAddress(void *, const char *);
IMP int WINAPI_ lstrlenA(const char *);
#else
#define lstrlenA(s) ((int)strlen(s))
#endif
typedef void *(*Copy)(void *, const void *, size_t);
typedef size_t (*Len)(const char *);
static Copy copy; static Len len;
#define ADD(x) __atomic_fetch_add(&(x), 1, __ATOMIC_RELAXED)
static uint32_t n_utils, n_report, n_memory, n_binding, n_nested, n_thread[4];
static uint32_t w_string, w_struct, w_text, w_binding, w_user;
static VkInstance inst; static VkPhysicalDevice pd; static VkDevice dev; static VkQueue queue;
static PFN_vkSubmitDebugUtilsMessageEXT submit;
static char mark;
static const void *mine; static uint32_t same_pointer, other_pointer;

static void string(const char *s) {
    size_t k = 0;
    if (!s) return;
    while (((const volatile char *)s)[k]) k++;
    if (len(s) != k || (size_t)lstrlenA(s) != k) ADD(w_string);
}
static void structure(const void *p, size_t n) {
    unsigned char b[256];
    const volatile unsigned char *own = p;
    if (!p) return;
    copy(b, p, n);
    for (size_t i = 0; i < n; i++) if (b[i] != own[i]) { ADD(w_struct); break; }
}
static int starts(const char *s, const char *with) { while (*with) if (*s++ != *with++) return 0; return 1; }
static VkBool32 VKAPI_PTR said(VkDebugUtilsMessageSeverityFlagBitsEXT s, VkDebugUtilsMessageTypeFlagsEXT t,
                               const VkDebugUtilsMessengerCallbackDataEXT *d, void *u) {
    ADD(n_utils);
    if (mine) { if (d == mine) same_pointer++; else other_pointer++; }
    if (u != &mark) ADD(w_user);
    structure(d, sizeof *d); string(d->pMessage); string(d->pMessageIdName);
    for (uint32_t i = 0; i < d->queueLabelCount; i++) {
        structure(&d->pQueueLabels[i], sizeof *d->pQueueLabels); string(d->pQueueLabels[i].pLabelName);
    }
    for (uint32_t i = 0; i < d->cmdBufLabelCount; i++) {
        structure(&d->pCmdBufLabels[i], sizeof *d->pCmdBufLabels); string(d->pCmdBufLabels[i].pLabelName);
    }
    for (uint32_t i = 0; i < d->objectCount; i++) {
        structure(&d->pObjects[i], sizeof *d->pObjects); string(d->pObjects[i].pObjectName);
    }
    for (const VkBaseInStructure *p = d->pNext; p; p = p->pNext)
        if (p->sType == VK_STRUCTURE_TYPE_DEVICE_ADDRESS_BINDING_CALLBACK_DATA_EXT) {
            const VkDeviceAddressBindingCallbackDataEXT *b = (const void *)p;
            structure(b, sizeof *b); ADD(n_binding);
            if (!b->baseAddress || !b->size) ADD(w_binding);
        }
    /* The program's own: each has its thread's number, queue labels, buffer labels and objects. */
    if (d->pMessage && starts(d->pMessage, "own ")) {
        uint32_t k = (uint32_t)(d->pMessage[4] - '0');
        int ok = k < 4 && d->queueLabelCount == 2 && d->cmdBufLabelCount == 1 && d->objectCount == 3 &&
            d->messageIdNumber == -77 && streq(d->pMessageIdName, "an id") && streq(d->pQueueLabels[0].pLabelName, "q0") &&
            streq(d->pQueueLabels[1].pLabelName, "q1") && d->pQueueLabels[1].color[3] == 0.5f &&
            streq(d->pCmdBufLabels[0].pLabelName, "c0") && streq(d->pObjects[0].pObjectName, "o0") &&
            !d->pObjects[1].pObjectName && streq(d->pObjects[2].pObjectName, "o2") && d->pObjects[2].objectHandle == 0x123456789abcull;
        if (!ok) ADD(w_text); else ADD(n_thread[k]);
        if (d->pMessage[5] == '1') {
            /* A command inside the callback (none that sends messages: the loader's lock is held). */
            const char *id = d->pMessageIdName, *o = d->pObjects[2].pObjectName;
            VkPhysicalDeviceProperties p = {0};
            vkGetPhysicalDeviceProperties(pd, &p);
            if (p.apiVersion) ADD(n_nested);
            if (d->pMessageIdName != id || !streq(id, "an id") || !streq(o, "o2") || d->pMessage[5] != '1') ADD(w_text);
        }
    }
    return VK_FALSE;
}
static VkBool32 VKAPI_PTR report(VkDebugReportFlagsEXT f, VkDebugReportObjectTypeEXT t, uint64_t o, size_t l, int32_t c,
                                 const char *layer, const char *text, void *u) {
    ADD(n_report);
    if (u != &mark) ADD(w_user);
    string(layer); string(text);
    return VK_FALSE;
}
static void VKAPI_PTR memory(const VkDeviceMemoryReportCallbackDataEXT *d, void *u) {
    ADD(n_memory);
    if (u != &mark || d->sType != VK_STRUCTURE_TYPE_DEVICE_MEMORY_REPORT_CALLBACK_DATA_EXT) ADD(w_user);
    structure(d, sizeof *d);
}
static void send(const char *text) {
    const VkDebugUtilsLabelEXT q[2] = {{.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_LABEL_EXT, .pLabelName = "q0"},
        {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_LABEL_EXT, .pLabelName = "q1", .color = {1, 2, 3, 0.5f}}};
    const VkDebugUtilsLabelEXT c = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_LABEL_EXT, .pLabelName = "c0"};
    const VkDebugUtilsObjectNameInfoEXT o[3] = {
        {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_NAME_INFO_EXT, .objectType = VK_OBJECT_TYPE_BUFFER, .objectHandle = 1, .pObjectName = "o0"},
        {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_NAME_INFO_EXT, .objectType = VK_OBJECT_TYPE_BUFFER, .objectHandle = 2},
        {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_NAME_INFO_EXT, .objectType = VK_OBJECT_TYPE_BUFFER, .objectHandle = 0x123456789abcull, .pObjectName = "o2"}};
    const VkDebugUtilsMessengerCallbackDataEXT d = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CALLBACK_DATA_EXT,
        .pMessageIdName = "an id", .messageIdNumber = -77, .pMessage = text, .queueLabelCount = 2, .pQueueLabels = q,
        .cmdBufLabelCount = 1, .pCmdBufLabels = &c, .objectCount = 3, .pObjects = o};
    submit(inst, VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT, VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, &d);
}
static void sends(void *arg) {
    char text[] = "own 00";
    text[4] = (char)('0' + (int)(size_t)arg);
    for (int i = 0; i < 500; i++) { text[5] = i & 1 ? '1' : '0'; send(text); }
}
static void test(void) {
#ifdef _WIN32
    void *crt = LoadLibraryA("msvcrt.dll");
    len = (Len)GetProcAddress(crt, "strlen"); copy = (Copy)GetProcAddress(crt, "memcpy");
#else
    len = strlen; copy = memcpy;
#endif
    static const char *const x[] = {"VK_EXT_debug_utils", "VK_EXT_debug_report"};
    VkDebugReportCallbackCreateInfoEXT ri = {.sType = VK_STRUCTURE_TYPE_DEBUG_REPORT_CALLBACK_CREATE_INFO_EXT,
        .flags = 0x1f, .pfnCallback = report, .pUserData = &mark};
    VkDebugUtilsMessengerCreateInfoEXT mi = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT, .pNext = &ri,
        .messageSeverity = 0x1111, .messageType = 7, .pfnUserCallback = said, .pUserData = &mark};
    VkApplicationInfo ai = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_1};
    VkInstanceCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pNext = &mi, .pApplicationInfo = &ai,
        .enabledExtensionCount = 2, .ppEnabledExtensionNames = x};
    MUST(vkCreateInstance(&ci, NULL, &inst));
    CHECK(n_utils > 0, "messages during vkCreateInstance");
    CHECK(n_report > 0, "reports during vkCreateInstance");
#define F(n) PFN_vk##n p##n = (PFN_vk##n)vkGetInstanceProcAddr(inst, "vk" #n)
    F(CreateDebugUtilsMessengerEXT); F(DestroyDebugUtilsMessengerEXT); F(CreateDebugReportCallbackEXT);
    F(DestroyDebugReportCallbackEXT); F(DebugReportMessageEXT); F(SetDebugUtilsObjectNameEXT);
    F(CmdBeginDebugUtilsLabelEXT); F(QueueBeginDebugUtilsLabelEXT);
    submit = (PFN_vkSubmitDebugUtilsMessageEXT)vkGetInstanceProcAddr(inst, "vkSubmitDebugUtilsMessageEXT");
    VkDebugUtilsMessengerEXT m; VkDebugReportCallbackEXT r;
    mi.pNext = NULL; mi.messageType = 7;
    MUST(pCreateDebugUtilsMessengerEXT(inst, &mi, NULL, &m));
    MUST(pCreateDebugReportCallbackEXT(inst, &ri, NULL, &r));

    uint32_t n = 1;
    vkEnumeratePhysicalDevices(inst, &n, &pd);
    send("own 10");
    uint32_t each = n_thread[1]; /* the loader and the driver may each pass it on */
    CHECK(each > 0, "a message of the program's own");
    /* "The parameters are passed on to the callback": the program's own pointer. */
    VkDebugUtilsMessengerCallbackDataEXT own = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CALLBACK_DATA_EXT, .pMessage = ""};
    mine = &own;
    submit(inst, VK_DEBUG_UTILS_MESSAGE_SEVERITY_WARNING_BIT_EXT, VK_DEBUG_UTILS_MESSAGE_TYPE_GENERAL_BIT_EXT, &own);
    mine = NULL;
    CHECK(same_pointer && !other_pointer, "the program's own structure: %u times itself, %u times another", same_pointer, other_pointer);
    n_thread[1] = 0;
    ThreadArg a[4]; Thread t[4];
    for (size_t i = 0; i < 4; i++) { a[i] = (ThreadArg){sends, (void *)i}; }
    for (int i = 1; i < 4; i++) t[i] = thread_start(&a[i]);
    for (int i = 1; i < 4; i++) thread_join(t[i]);
    CHECK(n_thread[1] == 500 * each && n_thread[2] == 500 * each && n_thread[3] == 500 * each, "messages on three threads: %u %u %u, %u each",
          n_thread[1], n_thread[2], n_thread[3], each);
    CHECK(n_nested == 750 * each, "commands inside a callback: %u", n_nested);
    uint32_t before = n_report;
    pDebugReportMessageEXT(inst, VK_DEBUG_REPORT_ERROR_BIT_EXT, VK_DEBUG_REPORT_OBJECT_TYPE_UNKNOWN_EXT, 0, 1, 2, "layer", "text");
    CHECK(n_report > before, "a report of the program's own");

    static VkExtensionProperties e[512]; n = 512;
    vkEnumerateDeviceExtensionProperties(pd, NULL, &n, e);
    const char *de[2]; uint32_t nd = 0; int has_report = 0, has_binding = 0;
    for (uint32_t i = 0; i < n; i++) {
        if (streq(e[i].extensionName, "VK_EXT_device_memory_report")) { has_report = 1; de[nd++] = "VK_EXT_device_memory_report"; }
        if (streq(e[i].extensionName, "VK_EXT_device_address_binding_report")) { has_binding = 1; de[nd++] = "VK_EXT_device_address_binding_report"; }
    }
    VkDebugUtilsMessengerEXT m2 = VK_NULL_HANDLE;
    if (has_binding) {
        mi.messageType = 15; /* and bindings, which need the extension */
        MUST(pCreateDebugUtilsMessengerEXT(inst, &mi, NULL, &m2));
    }
    float one = 1;
    VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueCount = 1, .pQueuePriorities = &one};
    VkPhysicalDeviceDeviceMemoryReportFeaturesEXT fr = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_DEVICE_MEMORY_REPORT_FEATURES_EXT, .deviceMemoryReport = 1};
    VkDeviceDeviceMemoryReportCreateInfoEXT mr = {.sType = VK_STRUCTURE_TYPE_DEVICE_DEVICE_MEMORY_REPORT_CREATE_INFO_EXT, .pNext = &fr,
        .pfnUserCallback = memory, .pUserData = &mark};
    VkPhysicalDeviceAddressBindingReportFeaturesEXT fb = {.sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_ADDRESS_BINDING_REPORT_FEATURES_EXT, .reportAddressBinding = 1};
    VkDeviceCreateInfo di = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi,
        .enabledExtensionCount = nd, .ppEnabledExtensionNames = de, .pNext = has_report ? (void *)&mr : has_binding ? (void *)&fb : NULL};
    MUST(vkCreateDevice(pd, &di, NULL, &dev));
    vkGetDeviceQueue(dev, 0, 0, &queue);
    VkMemoryAllocateInfo mai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = 1 << 20};
    VkDeviceMemory dm;
    MUST(vkAllocateMemory(dev, &mai, NULL, &dm));
    VkBufferCreateInfo bi = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = 4096, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT};
    VkBuffer b;
    MUST(vkCreateBuffer(dev, &bi, NULL, &b));
    VkDebugUtilsObjectNameInfoEXT on = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_OBJECT_NAME_INFO_EXT, .objectType = VK_OBJECT_TYPE_BUFFER,
        .objectHandle = (uint64_t)b, .pObjectName = "the buffer"};
    MUST(pSetDebugUtilsObjectNameEXT(dev, &on));
    VkCommandPoolCreateInfo pi = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO};
    VkCommandPool pool; VkCommandBuffer c;
    MUST(vkCreateCommandPool(dev, &pi, NULL, &pool));
    VkCommandBufferAllocateInfo cai = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 1};
    MUST(vkAllocateCommandBuffers(dev, &cai, &c));
    on.objectType = VK_OBJECT_TYPE_COMMAND_BUFFER; on.objectHandle = (uint64_t)(uintptr_t)c; on.pObjectName = "the commands";
    MUST(pSetDebugUtilsObjectNameEXT(dev, &on));
    VkCommandBufferBeginInfo bb = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO};
    MUST(vkBeginCommandBuffer(c, &bb));
    VkDebugUtilsLabelEXT l = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_LABEL_EXT, .pLabelName = "outer"};
    pCmdBeginDebugUtilsLabelEXT(c, &l);
    l.pLabelName = "inner";
    pCmdBeginDebugUtilsLabelEXT(c, &l);
    pQueueBeginDebugUtilsLabelEXT(queue, &l);
    vkEndCommandBuffer(c);
    vkFreeCommandBuffers(dev, pool, 1, &c);
    vkDestroyCommandPool(dev, pool, NULL);
    vkDestroyBuffer(dev, b, NULL);
    vkFreeMemory(dev, dm, NULL);
    vkDestroyDevice(dev, NULL);
    say("memory reports: %s\n", !has_report ? "no extension" : n_memory ? "yes" : "none");
    say("address bindings: %s\n", !has_binding ? "no extension" : n_binding ? "yes" : "none");
    if (m2) pDestroyDebugUtilsMessengerEXT(inst, m2, NULL);
    pDestroyDebugUtilsMessengerEXT(inst, m, NULL);
    pDestroyDebugReportCallbackEXT(inst, r, NULL);
    vkDestroyInstance(inst, NULL);
    CHECK(!w_string, "strings, by strlen and lstrlenA: %u wrong", w_string);
    CHECK(!w_struct, "structures, by memcpy: %u wrong", w_struct);
    CHECK(!w_text, "the program's own messages: %u wrong", w_text);
    CHECK(!w_binding, "bindings: %u without an address", w_binding);
    CHECK(!w_user, "user data: %u wrong", w_user);
}
VT_MAIN(test)
