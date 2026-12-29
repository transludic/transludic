/* VK_EXT_external_memory_host on the direct run: offered, and does an import of the program's memory work? */
#include "vt.h"
#ifdef _WIN32
IMP void *WINAPI_ VirtualAlloc(void *, size_t, DWORD, DWORD);
#else
#include <sys/mman.h>
static void *VirtualAlloc(void *at, size_t n, int kind, int protect) {
    return mmap(at, n, PROT_READ | PROT_WRITE, MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
}
#endif
static void test(void) {
    open_instance(0, NULL);
    uint32_t n = 0, found = 0;
    static VkExtensionProperties e[400];
    MUST(vkEnumerateDeviceExtensionProperties(g_pd, NULL, &n, NULL));
    if (n > 400) n = 400;
    vkEnumerateDeviceExtensionProperties(g_pd, NULL, &n, e);
    for (uint32_t i = 0; i < n; i++) found |= streq(e[i].extensionName, "VK_EXT_external_memory_host");
    say("VK_EXT_external_memory_host: %s\n", found ? "offered" : "not offered");
    if (found) {
        static const char *const x[] = {"VK_EXT_external_memory_host", "VK_KHR_external_memory"};
        open_device(NULL, 1, x);
        PFN_vkGetMemoryHostPointerPropertiesEXT q = (PFN_vkGetMemoryHostPointerPropertiesEXT)vkGetDeviceProcAddr(g_dev, "vkGetMemoryHostPointerPropertiesEXT");
        static const char *const what[] = {"VirtualAlloc", "image data"};
        static char image[131072];
        for (int k = 0; k < 2; k++) {
            void *p = k ? (void *)(((uintptr_t)image + 65535) & ~(uintptr_t)65535) : VirtualAlloc(0, 65536, 0x3000, 4);
            memset(p, 1, 65536);
            VkMemoryHostPointerPropertiesEXT pr = {.sType = VK_STRUCTURE_TYPE_MEMORY_HOST_POINTER_PROPERTIES_EXT};
            VkResult r = q(g_dev, VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, p, &pr);
            uint32_t t = 0;
            while (t < 31 && !(pr.memoryTypeBits >> t & 1)) t++;
            VkImportMemoryHostPointerInfoEXT im = {.sType = VK_STRUCTURE_TYPE_IMPORT_MEMORY_HOST_POINTER_INFO_EXT, .handleType = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT, .pHostPointer = p};
            VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .pNext = &im, .allocationSize = 65536, .memoryTypeIndex = t};
            VkDeviceMemory m = VK_NULL_HANDLE;
            VkResult a = vkAllocateMemory(g_dev, &ai, NULL, &m);
            say("%s: properties %d, types %x; import %d\n", what[k], (int)r, pr.memoryTypeBits, (int)a);
            if (!a) {
                /* The device copies out of it and back into it: 32 KB each way. */
                VkExternalMemoryBufferCreateInfo xi = {.sType = VK_STRUCTURE_TYPE_EXTERNAL_MEMORY_BUFFER_CREATE_INFO, .handleTypes = VK_EXTERNAL_MEMORY_HANDLE_TYPE_HOST_ALLOCATION_BIT_EXT};
                VkBufferCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .pNext = &xi, .size = 65536, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT};
                VkBuffer b;
                MUST(vkCreateBuffer(g_dev, &ci, NULL, &b));
                MUST(vkBindBufferMemory(g_dev, b, m, 0));
                for (uint32_t i = 0; i < 8192; i++) ((volatile uint32_t *)p)[i] = i * 2654435761u + (uint32_t)k;
                VkCommandBuffer c = cmd_begin(g_pool);
                VkBufferCopy bc = {0, 32768, 32768};
                vkCmdCopyBuffer(c, b, b, 1, &bc);
                barrier(c, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT);
                MUST(vkEndCommandBuffer(c));
                VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &c};
                MUST(vkQueueSubmit(g_queue, 1, &si, VK_NULL_HANDLE));
                MUST(vkQueueWaitIdle(g_queue));
                uint32_t bad = 0;
                for (uint32_t i = 0; i < 8192; i++) bad += ((volatile uint32_t *)p)[8192 + i] != i * 2654435761u + (uint32_t)k;
                CHECK(!bad, "copied by the device: %u words wrong", bad);
                vkDestroyBuffer(g_dev, b, NULL);
                vkFreeMemory(g_dev, m, NULL);
            }
        }
        close_all();
    }
}
VT_MAIN(test)
