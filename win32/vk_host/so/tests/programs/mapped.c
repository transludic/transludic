/* Memory that stays mapped, the way DOOM uses it: mapped once, written and flushed for every
 * submit, read back after the fence without vkInvalidateMappedMemoryRanges. Coherent memory needs
 * neither flush nor invalidate (specification, "Host Access to Device Memory Objects"). */
#include "vt.h"
#define SIZE 0x100000u /* 1 MB */
#define FRAMES 200u
static VkFence fence;
static void submit_wait(VkCommandBuffer c) {
    VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &c};
    MUST(V(vkQueueSubmit)(g_queue, 1, &si, fence));
    MUST(V(vkWaitForFences)(g_dev, 1, &fence, VK_TRUE, UINT64_MAX));
    MUST(V(vkResetFences)(g_dev, 1, &fence));
}
static void test(void) {
    open_instance(0, NULL);
    open_device(NULL, 0, NULL);
    VkFenceCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, .flags = VK_FENCE_CREATE_SIGNALED_BIT};
    MUST(V(vkCreateFence)(g_dev, &fi, NULL, &fence));
    MUST(V(vkWaitForFences)(g_dev, 1, &fence, VK_TRUE, 0)); /* created signalled */
    MUST(V(vkResetFences)(g_dev, 1, &fence));
    CHECK(V(vkWaitForFences)(g_dev, 1, &fence, VK_TRUE, 0) == VK_TIMEOUT, "an unsignalled fence times out");

    /* Every mappable memory type a buffer may use. */
    const VkBufferUsageFlags use = VK_BUFFER_USAGE_TRANSFER_SRC_BIT | VK_BUFFER_USAGE_TRANSFER_DST_BIT;
    for (uint32_t t = 0; t < g_mp.memoryTypeCount; t++) {
        VkMemoryPropertyFlags pf = g_mp.memoryTypes[t].propertyFlags;
        if (!(pf & VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT)) continue;
        VkBufferCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = SIZE, .usage = use};
        VkBuffer up, down;
        MUST(V(vkCreateBuffer)(g_dev, &ci, NULL, &up));
        MUST(V(vkCreateBuffer)(g_dev, &ci, NULL, &down));
        VkMemoryRequirements mr;
        V(vkGetBufferMemoryRequirements)(g_dev, up, &mr);
        if (!(mr.memoryTypeBits & (1u << t))) { V(vkDestroyBuffer)(g_dev, up, NULL); V(vkDestroyBuffer)(g_dev, down, NULL); continue; }
        /* Both buffers in one allocation, as a game's memory block has them. */
        uint32_t al = (uint32_t)mr.alignment, second = ((uint32_t)mr.size + al - 1) & ~(al - 1);
        VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = second + mr.size, .memoryTypeIndex = t};
        VkDeviceMemory m;
        MUST(V(vkAllocateMemory)(g_dev, &ai, NULL, &m));
        MUST(V(vkBindBufferMemory)(g_dev, up, m, 0));
        MUST(V(vkBindBufferMemory)(g_dev, down, m, second));
        void *p = NULL;
        MUST(V(vkMapMemory)(g_dev, m, 0, VK_WHOLE_SIZE, 0, &p));
        VkPhysicalDeviceProperties pr;
        V(vkGetPhysicalDeviceProperties)(g_pd, &pr);
        CHECK(((uintptr_t)p & ((uintptr_t)pr.limits.minMemoryMapAlignment - 1)) == 0, "the address is aligned to minMemoryMapAlignment");
        volatile uint32_t *src = p, *dst = (volatile uint32_t *)((char *)p + second);
        uint32_t bad = 0;
        int coherent = !!(pf & VK_MEMORY_PROPERTY_HOST_COHERENT_BIT);
        for (uint32_t f = 0; f < FRAMES; f++) {
            uint32_t at = f * 4096 % SIZE / 4;
            for (uint32_t i = 0; i < 1024; i++) src[at + i] = f * 65537 + i;
            VkMappedMemoryRange r = {.sType = VK_STRUCTURE_TYPE_MAPPED_MEMORY_RANGE, .memory = m, .size = VK_WHOLE_SIZE};
            /* Odd frames: no flush, which coherent memory allows. */
            if (!coherent || !(f & 1)) MUST(V(vkFlushMappedMemoryRanges)(g_dev, 1, &r));
            VkCommandBuffer c = cmd_begin(g_pool);
            VkBufferCopy bc = {at * 4, at * 4, 4096};
            V(vkCmdCopyBuffer)(c, up, down, 1, &bc);
            barrier(c, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT);
            MUST(V(vkEndCommandBuffer)(c));
            submit_wait(c);
            V(vkFreeCommandBuffers)(g_dev, g_pool, 1, &c);
            if (coherent)
                for (uint32_t i = 0; i < 1024; i++) bad += dst[at + i] != f * 65537 + i;
        }
        CHECK(!bad, "kept mapped over %u submits: %u words wrong", FRAMES, bad);
        /* Unmap and map again, at an offset: the contents stay. */
        if (coherent) {
            uint32_t want = dst[300];
            V(vkUnmapMemory)(g_dev, m);
            MUST(V(vkMapMemory)(g_dev, m, second + 1024, 4096, 0, &p));
            CHECK(((uint32_t *)p)[300 - 256] == want, "mapped again at an offset: same contents");
            CHECK((((uintptr_t)p - 1024) & ((uintptr_t)pr.limits.minMemoryMapAlignment - 1)) == (second & ((uint32_t)pr.limits.minMemoryMapAlignment - 1)),
                  "the address minus the offset is aligned");
        }
        /* Freed while mapped: that unmaps it. */
        V(vkDestroyBuffer)(g_dev, up, NULL);
        V(vkDestroyBuffer)(g_dev, down, NULL);
        V(vkFreeMemory)(g_dev, m, NULL);
    }
    /* Many allocations mapped at once, none overlapping another. */
    enum { MANY = 24 };
    Buf b[MANY];
    for (uint32_t i = 0; i < MANY; i++) {
        b[i] = buffer(65536 * (1 + i % 3), use, HOST_MEM);
        for (uint32_t k = 0; k < 16384; k++) ((uint32_t *)b[i].p)[k] = i << 24 | k;
    }
    uint32_t bad = 0;
    for (uint32_t i = 0; i < MANY; i++)
        for (uint32_t k = 0; k < 16384; k++) bad += ((uint32_t *)b[i].p)[k] != (i << 24 | k);
    CHECK(!bad, "%u mapped allocations keep their contents apart", (unsigned)MANY);
    for (uint32_t i = 0; i < MANY; i++) drop(&b[i]);
    /* Map, unmap and free over and over: address space must come back. 1000 x 16 MB is far more
     * than a 32-bit address space. */
    for (uint32_t i = 0; i < 1000; i++) {
        Buf x = buffer(16u << 20, use, HOST_MEM);
        *(uint32_t *)x.p = i;
        if (i & 1) x.p = NULL; /* every other one is freed while mapped */
        drop(&x);
    }
    say("ok   1000 times 16 MB mapped and freed\n");
#if defined _WIN32 && !defined _WIN64
    /* Fill the address space: the call must fail with one of its documented errors, and the
     * program must go on. Only in a 32-bit one: 8 GB fit in a 64-bit one, and success is right. */
    static Buf fill[128];
    uint32_t n = 0;
    VkResult r = VK_SUCCESS;
    for (; n < 128 && !r; n++) {
        VkBufferCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = 64u << 20, .usage = use};
        MUST(vkCreateBuffer(g_dev, &ci, NULL, &fill[n].b));
        VkMemoryRequirements mr;
        vkGetBufferMemoryRequirements(g_dev, fill[n].b, &mr);
        VkMemoryAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO, .allocationSize = mr.size, .memoryTypeIndex = memtype(mr.memoryTypeBits, HOST_MEM)};
        r = vkAllocateMemory(g_dev, &ai, NULL, &fill[n].m);
        if (r) { fill[n].m = VK_NULL_HANDLE; continue; }
        r = vkMapMemory(g_dev, fill[n].m, 0, VK_WHOLE_SIZE, 0, &fill[n].p);
        if (r) fill[n].p = NULL;
    }
    CHECK(r == VK_ERROR_MEMORY_MAP_FAILED || r == VK_ERROR_OUT_OF_HOST_MEMORY || r == VK_ERROR_OUT_OF_DEVICE_MEMORY, "full address space gives a documented error");
    for (uint32_t i = 0; i < n; i++) drop(&fill[i]);
    Buf again = buffer(64u << 20, use, HOST_MEM);
    drop(&again);
    say("ok   mapping works again afterwards\n");
#endif
    V(vkDestroyFence)(g_dev, fence, NULL);
    close_all();
}
VT_MAIN(test)
