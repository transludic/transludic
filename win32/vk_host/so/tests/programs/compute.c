/* A compute shader with specialization constants, storage buffers and a dynamic uniform buffer;
 * the result is read back and compared with the same sum done here. */
#include "vt.h"
#include "shaders/mul_comp.h"
#define N 4096u
static void test(void) {
    open_instance(0, NULL);
    open_device(NULL, 0, NULL);
    VkPhysicalDeviceProperties p;
    V(vkGetPhysicalDeviceProperties)(g_pd, &p);
    uint32_t step = (uint32_t)p.limits.minUniformBufferOffsetAlignment;
    if (step < 16) step = 16;
    Buf a = buffer(N * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, HOST_MEM);
    Buf dev = buffer(N * 4, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    Buf back = buffer(N * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, HOST_MEM);
    Buf u = buffer(step * 2, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT, HOST_MEM);
    for (uint32_t i = 0; i < N; i++) ((uint32_t *)a.p)[i] = i * 2654435761u;
    *(uint32_t *)u.p = 1;
    *(uint32_t *)((char *)u.p + step) = 1000;

    VkDescriptorSetLayoutBinding b[3] = {
        {.binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT, .pImmutableSamplers = GARBAGE},
        {.binding = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT},
        {.binding = 2, .descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT}};
    VkDescriptorSetLayoutCreateInfo li = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = 3, .pBindings = b};
    VkDescriptorSetLayout dl;
    MUST(V(vkCreateDescriptorSetLayout)(g_dev, &li, NULL, &dl));
    VkPipelineLayoutCreateInfo pli = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .setLayoutCount = 1, .pSetLayouts = &dl};
    VkPipelineLayout pl;
    MUST(V(vkCreatePipelineLayout)(g_dev, &pli, NULL, &pl));
    /* Two pipelines in one call, each with its own constants: arrays of structures that point to
     * structures that point to data. */
    VkShaderModule sm = shader(mul_comp, sizeof mul_comp);
    static const struct { uint32_t pad, add, mul; } c[2] = {{9, 5, 3}, {9, 7, 1}};
    VkSpecializationMapEntry me[2] = {{0, offsetof(__typeof__(c[0]), mul), 4}, {1, offsetof(__typeof__(c[0]), add), 4}};
    VkSpecializationInfo si[2] = {{2, me, sizeof c[0], &c[0]}, {2, me, sizeof c[1], &c[1]}};
    VkComputePipelineCreateInfo ci[2];
    for (int i = 0; i < 2; i++)
        ci[i] = (VkComputePipelineCreateInfo){.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO, .layout = pl, .basePipelineIndex = -1,
            .stage = {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = sm, .pName = "main", .pSpecializationInfo = &si[i]}};
    VkPipeline pipe[2];
    MUST(V(vkCreateComputePipelines)(g_dev, VK_NULL_HANDLE, 2, ci, NULL, pipe));
    V(vkDestroyShaderModule)(g_dev, sm, NULL);

    VkDescriptorPoolSize ps[2] = {{VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 4}, {VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, 2}};
    VkDescriptorPoolCreateInfo dpi = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, .maxSets = 2, .poolSizeCount = 2, .pPoolSizes = ps};
    VkDescriptorPool dp;
    MUST(V(vkCreateDescriptorPool)(g_dev, &dpi, NULL, &dp));
    for (int round = 0; round < 2; round++) { /* the second round after vkResetDescriptorPool */
        VkDescriptorSetLayout two[2] = {dl, dl};
        VkDescriptorSetAllocateInfo dai = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, .descriptorPool = dp, .descriptorSetCount = 2, .pSetLayouts = two};
        VkDescriptorSet ds[2];
        MUST(V(vkAllocateDescriptorSets)(g_dev, &dai, ds));
        CHECK(ds[0] && ds[1] && ds[0] != ds[1], "two descriptor sets");
        /* Set 0 by writes: the two unused pointers of a buffer write are ignored. */
        VkDescriptorBufferInfo bi[3] = {{a.b, 0, VK_WHOLE_SIZE}, {dev.b, 0, N * 4}, {u.b, 0, 16}};
        VkWriteDescriptorSet w[2] = {
            {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = ds[0], .dstBinding = 0, .descriptorCount = 2 /* runs on into binding 1 */,
             .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, .pBufferInfo = bi, .pImageInfo = GARBAGE, .pTexelBufferView = GARBAGE},
            {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = ds[0], .dstBinding = 2, .descriptorCount = 1,
             .descriptorType = VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER_DYNAMIC, .pBufferInfo = bi + 2, .pImageInfo = GARBAGE, .pTexelBufferView = GARBAGE}};
        V(vkUpdateDescriptorSets)(g_dev, 2, w, 0, NULL);
        /* Set 1 by copying set 0. */
        VkCopyDescriptorSet cp[3];
        for (uint32_t i = 0; i < 3; i++)
            cp[i] = (VkCopyDescriptorSet){.sType = VK_STRUCTURE_TYPE_COPY_DESCRIPTOR_SET, .srcSet = ds[0], .srcBinding = i, .dstSet = ds[1], .dstBinding = i, .descriptorCount = 1};
        V(vkUpdateDescriptorSets)(g_dev, 0, NULL, 3, cp);

        VkCommandBuffer cb = cmd_begin(g_pool);
        uint32_t off = round ? step : 0;
        V(vkCmdBindPipeline)(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pipe[round]);
        V(vkCmdBindDescriptorSets)(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pl, 0, 1, &ds[round], 1, &off);
        V(vkCmdDispatch)(cb, N / 64, 1, 1);
        VkBufferMemoryBarrier bb = {.sType = VK_STRUCTURE_TYPE_BUFFER_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT,
            .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .buffer = dev.b, .size = VK_WHOLE_SIZE};
        V(vkCmdPipelineBarrier)(cb, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 1, &bb, 0, NULL);
        VkBufferCopy bc[2] = {{0, 0, N * 2}, {N * 2, N * 2, N * 2}};
        V(vkCmdCopyBuffer)(cb, dev.b, back.b, 2, bc);
        barrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT);
        cmd_run(g_pool, cb);
        uint32_t bad = 0;
        for (uint32_t i = 0; i < N; i++)
            bad += ((uint32_t *)back.p)[i] != ((uint32_t *)a.p)[i] * c[round].mul + c[round].add + (round ? 1000 : 1) + i;
        CHECK(!bad, "round %d: %u of %u results wrong", round, bad, N);
        MUST(V(vkResetDescriptorPool)(g_dev, dp, 0));
    }
    V(vkDestroyDescriptorPool)(g_dev, dp, NULL);
    V(vkDestroyPipeline)(g_dev, pipe[0], NULL);
    V(vkDestroyPipeline)(g_dev, pipe[1], NULL);
    V(vkDestroyPipelineLayout)(g_dev, pl, NULL);
    V(vkDestroyDescriptorSetLayout)(g_dev, dl, NULL);
    drop(&a); drop(&dev); drop(&back); drop(&u);
    close_all();
}
VT_MAIN(test)
