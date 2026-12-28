/* A pointer that no memory is behind, given to the driver: the run has to end with a line that names the function. */
#include "vt.h"
static void test(void) {
    open_instance(0, NULL);
    vkGetPhysicalDeviceMemoryProperties(g_pd, (VkPhysicalDeviceMemoryProperties *)(uintptr_t)0xdeadbee8u);
}
VT_MAIN(test)
