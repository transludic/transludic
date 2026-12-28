/* What the program is told: devices, limits, queues, memory, features, formats, extensions. The
 * whole output is compared with the native run on the same driver, so a wrongly converted
 * structure (VkPhysicalDeviceLimits holds a size_t) shows as a different line. */
#include "vt.h"
static void test(void) {
    open_instance(0, NULL);
    uint32_t n = 0;
    MUST(V(vkEnumeratePhysicalDevices)(g_inst, &n, NULL));
    say("devices %u\n", n);
    VkPhysicalDeviceProperties p;
    V(vkGetPhysicalDeviceProperties)(g_pd, &p);
    /* apiVersion may legitimately be lower than native (our cap), so only its floor is checked. */
    CHECK(p.apiVersion >= VK_API_VERSION_1_0, "api version at least 1.0");
    say("vendor %x device %x type %d driver %x name %s\n", p.vendorID, p.deviceID, (int)p.deviceType, p.driverVersion, p.deviceName);
    say("cache uuid %x\n", hash(p.pipelineCacheUUID, VK_UUID_SIZE));
    const VkPhysicalDeviceLimits *l = &p.limits;
    say("limits %u %u %u %u %u\n", l->maxImageDimension1D, l->maxImageDimension2D, l->maxImageDimension3D, l->maxImageDimensionCube, l->maxMemoryAllocationCount);
    /* The fields before, at and after the size_t. */
    say("granularity %X sparse %X sets %u viewportSubPixelBits %u\n", l->bufferImageGranularity, l->sparseAddressSpaceSize, l->maxBoundDescriptorSets, l->viewportSubPixelBits);
    say("minMemoryMapAlignment %X texel %X uniform %X storage %X\n", (uint64_t)l->minMemoryMapAlignment, l->minTexelBufferOffsetAlignment, l->minUniformBufferOffsetAlignment, l->minStorageBufferOffsetAlignment);
    say("copy offset %X pitch %X atom %X\n", l->optimalBufferCopyOffsetAlignment, l->optimalBufferCopyRowPitchAlignment, l->nonCoherentAtomSize);
    uint32_t period;
    memcpy(&period, &l->timestampPeriod, 4);
    say("timestampPeriod bits %x\n", period);
    say("sparse %u %u %u %u %u\n", p.sparseProperties.residencyStandard2DBlockShape, p.sparseProperties.residencyStandard2DMultisampleBlockShape,
        p.sparseProperties.residencyStandard3DBlockShape, p.sparseProperties.residencyAlignedMipSize, p.sparseProperties.residencyNonResidentStrict);

    VkQueueFamilyProperties q[16];
    uint32_t nq = 0;
    V(vkGetPhysicalDeviceQueueFamilyProperties)(g_pd, &nq, NULL);
    CHECK(nq > 0 && nq <= 16, "queue families counted");
    V(vkGetPhysicalDeviceQueueFamilyProperties)(g_pd, &nq, q);
    for (uint32_t i = 0; i < nq; i++) say("family %u flags %x count %u bits %u\n", i, q[i].queueFlags, q[i].queueCount, q[i].timestampValidBits);

    /* Memory types and heaps are the layer's to change (host-visible types it can't offer), so only the promises
     * of the specification are checked: "Device Memory", requirements on memory types. */
    V(vkGetPhysicalDeviceMemoryProperties)(g_pd, &g_mp);
    CHECK(memtype(~0u, HOST_MEM) != ~0u, "a host-visible and coherent memory type exists");
    CHECK(memtype(~0u, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT) != ~0u, "a device-local memory type exists");
    int order = 1, heaps = 1;
    for (uint32_t a = 0; a < g_mp.memoryTypeCount; a++) {
        heaps &= g_mp.memoryTypes[a].heapIndex < g_mp.memoryHeapCount;
        for (uint32_t b = a + 1; b < g_mp.memoryTypeCount; b++) {
            VkMemoryPropertyFlags x = g_mp.memoryTypes[a].propertyFlags, y = g_mp.memoryTypes[b].propertyFlags;
            if (x != y && (x & y) == y) order = 0; /* a strict superset may not come first */
        }
    }
    CHECK(heaps, "every type names an existing heap");
    /* The specification demands this order, but Intel's Mesa driver breaks it: reported, not judged. */
    say("host types ordered by the rule %d\n", order);

    VkPhysicalDeviceFeatures f;
    V(vkGetPhysicalDeviceFeatures)(g_pd, &f);
    const VkBool32 *fb = (const VkBool32 *)&f;
    say("features ");
    int boolean = 1;
    for (uint32_t i = 0; i < sizeof f / 4; i++) { boolean &= fb[i] <= 1; say("%u", fb[i]); }
    say("\n");
    CHECK(boolean, "features are 0 or 1");
    /* DOOM's formats and the ones it falls back to. */
    static const VkFormat fmt[] = {VK_FORMAT_B8G8R8A8_UNORM, VK_FORMAT_R8G8B8A8_UNORM, VK_FORMAT_R8_UNORM, VK_FORMAT_R16G16B16A16_SFLOAT,
        VK_FORMAT_D24_UNORM_S8_UINT, VK_FORMAT_D32_SFLOAT_S8_UINT, VK_FORMAT_D32_SFLOAT, VK_FORMAT_BC1_RGB_UNORM_BLOCK, VK_FORMAT_BC3_UNORM_BLOCK, VK_FORMAT_BC5_UNORM_BLOCK, VK_FORMAT_BC7_UNORM_BLOCK};
    for (uint32_t i = 0; i < COUNT(fmt); i++) {
        VkFormatProperties fp;
        V(vkGetPhysicalDeviceFormatProperties)(g_pd, fmt[i], &fp);
        say("format %d linear %x optimal %x buffer %x\n", (int)fmt[i], fp.linearTilingFeatures, fp.optimalTilingFeatures, fp.bufferFeatures);
    }
    /* The extension list is the layer's own; the swapchain must be in it. */
    static VkExtensionProperties e[512];
    n = COUNT(e);
    MUST(V(vkEnumerateDeviceExtensionProperties)(g_pd, NULL, &n, e));
    int swap = 0;
    for (uint32_t i = 0; i < n; i++) swap |= streq(e[i].extensionName, VK_KHR_SWAPCHAIN_EXTENSION_NAME);
    CHECK(swap, "VK_KHR_swapchain is offered");
    V(vkDestroyInstance)(g_inst, NULL);
}
VT_MAIN(test)
