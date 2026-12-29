/* A message that comes from the loader or the driver, in the hands of Windows functions: what most programs do in their
 * debug callback is printf("%s\n", data->pMessage), or OutputDebugStringA, strcpy, strlen of it. The specification,
 * VkDebugUtilsMessengerCallbackDataEXT: pMessage is a null-terminated UTF-8 string. */
#include "vt.h"
#ifdef _WIN32
IMP void *WINAPI_ LoadLibraryA(const char *);
IMP void *WINAPI_ GetProcAddress(void *, const char *);
IMP int WINAPI_ lstrlenA(const char *);
#else
#include <stdio.h>
#define lstrlenA(s) ((int)strlen(s))
#endif
typedef size_t (*Len)(const char *);
typedef int (*Print)(char *, const char *, ...);
static Len len; static Print print;
static uint32_t n, w_len, w_lstr, w_print;
static size_t own_len(const char *s) { size_t k = 0; while (((const volatile char *)s)[k]) k++; return k; }
static VkBool32 VKAPI_PTR said(VkDebugUtilsMessageSeverityFlagBitsEXT s, VkDebugUtilsMessageTypeFlagsEXT t,
                               const VkDebugUtilsMessengerCallbackDataEXT *d, void *u) {
    static char text[8192];
    size_t k = own_len(d->pMessage);
    n++;
    if (len(d->pMessage) != k) w_len++;
    if ((size_t)lstrlenA(d->pMessage) != k) w_lstr++;
    int same = print(text, "%s", d->pMessage) == (int)k;
    for (size_t i = 0; same && i < k; i++) same = text[i] == d->pMessage[i];
    if (!same) w_print++;
    return VK_FALSE;
}
static void test(void) {
#ifdef _WIN32
    void *crt = LoadLibraryA("msvcrt.dll");
    len = (Len)GetProcAddress(crt, "strlen"); print = (Print)GetProcAddress(crt, "sprintf");
#else
    len = strlen; print = sprintf;
#endif
    static const char *const x[] = {"VK_EXT_debug_utils"};
    VkDebugUtilsMessengerCreateInfoEXT mi = {.sType = VK_STRUCTURE_TYPE_DEBUG_UTILS_MESSENGER_CREATE_INFO_EXT,
        .messageSeverity = 0x1111, .messageType = 7, .pfnUserCallback = said};
    VkApplicationInfo ai = {.sType = VK_STRUCTURE_TYPE_APPLICATION_INFO, .apiVersion = VK_API_VERSION_1_0};
    VkInstanceCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .pNext = &mi, .pApplicationInfo = &ai,
        .enabledExtensionCount = 1, .ppEnabledExtensionNames = x};
    VkInstance i;
    MUST(vkCreateInstance(&ci, NULL, &i));
    CHECK(n > 0, "messages during vkCreateInstance");
    CHECK(!w_len, "msvcrt's strlen of a message: %u wrong", w_len);
    CHECK(!w_lstr, "lstrlenA of a message: %u wrong", w_lstr);
    CHECK(!w_print, "msvcrt's sprintf(\"%%s\") of a message: %u wrong", w_print);
    vkDestroyInstance(i, NULL);
}
VT_MAIN(test)
