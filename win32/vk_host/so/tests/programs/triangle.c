/* Drawing without a window: a textured quad that writes stencil, then a triangle drawn with
 * indirect arguments where the stencil allows it, in a 64x64 image that is copied to memory.
 * The checked pixels follow from the specification's sampling rule (a pixel is covered when its
 * centre is inside); the hash of the whole image is compared with the native run. */
#include "vt.h"
#include "shaders/tri_vert.h"
#include "shaders/tri_frag.h"
#define W 64u
typedef struct { float pos[3], col[4], uv[2]; } Vertex;
static VkDeviceMemory image(VkFormat f, uint32_t w, VkImageUsageFlags use, VkImageAspectFlags asp, VkImage *im, VkImageView *vw) {
    VkImageCreateInfo ci = {.sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO, .imageType = VK_IMAGE_TYPE_2D, .format = f, .extent = {w, w, 1}, .mipLevels = 1, .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL, .usage = use, .pQueueFamilyIndices = GARBAGE};
    MUST(V(vkCreateImage)(g_dev, &ci, NULL, im));
    VkMemoryRequirements mr;
    V(vkGetImageMemoryRequirements)(g_dev, *im, &mr);
    VkDeviceMemory m = allocate(mr, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT);
    MUST(V(vkBindImageMemory)(g_dev, *im, m, 0));
    VkImageViewCreateInfo vi = {.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = *im, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = f, .subresourceRange = {asp, 0, 1, 0, 1}};
    MUST(V(vkCreateImageView)(g_dev, &vi, NULL, vw));
    return m;
}
static void image_barrier(VkCommandBuffer c, VkImage im, VkImageLayout from, VkImageLayout to, VkPipelineStageFlags ss, VkPipelineStageFlags ds, VkAccessFlags sa, VkAccessFlags da) {
    VkImageMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .srcAccessMask = sa, .dstAccessMask = da, .oldLayout = from, .newLayout = to,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .image = im, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
    V(vkCmdPipelineBarrier)(c, ss, ds, 0, 0, NULL, 0, NULL, 1, &b);
}
static uint32_t px(const uint32_t *p, uint32_t x, uint32_t y) { return p[y * W + x]; }

static void test(void) {
    open_instance(0, NULL);
    /* DOOM asks for its features without looking; here only for what the device has. */
    VkPhysicalDeviceFeatures have, want = {0};
    V(vkGetPhysicalDeviceFeatures)(g_pd, &have);
    want.occlusionQueryPrecise = have.occlusionQueryPrecise;
    want.depthBiasClamp = have.depthBiasClamp;
    open_device(&want, 0, NULL);
    VkFormat zf = VK_FORMAT_D24_UNORM_S8_UINT;
    VkFormatProperties fp;
    V(vkGetPhysicalDeviceFormatProperties)(g_pd, zf, &fp);
    if (!(fp.optimalTilingFeatures & VK_FORMAT_FEATURE_DEPTH_STENCIL_ATTACHMENT_BIT)) zf = VK_FORMAT_D32_SFLOAT_S8_UINT;
    const VkFormat cf = VK_FORMAT_B8G8R8A8_UNORM;
    VkImage ci, zi, ti;
    VkImageView cv, zv, tv;
    VkDeviceMemory cm = image(cf, W, VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT, VK_IMAGE_ASPECT_COLOR_BIT, &ci, &cv);
    VkDeviceMemory zm = image(zf, W, VK_IMAGE_USAGE_DEPTH_STENCIL_ATTACHMENT_BIT, VK_IMAGE_ASPECT_DEPTH_BIT | VK_IMAGE_ASPECT_STENCIL_BIT, &zi, &zv);
    VkDeviceMemory tm = image(VK_FORMAT_R8G8B8A8_UNORM, 4, VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT, VK_IMAGE_ASPECT_COLOR_BIT, &ti, &tv);

    VkAttachmentDescription at[2] = {
        {.format = cf, .samples = 1, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE, .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
         .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE, .finalLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL},
        {.format = zf, .samples = 1, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_DONT_CARE, .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_CLEAR,
         .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE, .finalLayout = VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL}};
    VkAttachmentReference cr = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL}, zr = {1, VK_IMAGE_LAYOUT_DEPTH_STENCIL_ATTACHMENT_OPTIMAL};
    VkSubpassDescription sp = {.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS, .colorAttachmentCount = 1, .pColorAttachments = &cr, .pDepthStencilAttachment = &zr,
        .pInputAttachments = GARBAGE, .pPreserveAttachments = GARBAGE}; /* counts are 0 */
    VkSubpassDependency dep = {.srcSubpass = 0, .dstSubpass = VK_SUBPASS_EXTERNAL, .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, .dstStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT,
        .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT};
    VkRenderPassCreateInfo ri = {.sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, .attachmentCount = 2, .pAttachments = at, .subpassCount = 1, .pSubpasses = &sp, .dependencyCount = 1, .pDependencies = &dep};
    VkRenderPass rp;
    MUST(V(vkCreateRenderPass)(g_dev, &ri, NULL, &rp));
    VkImageView fv[2] = {cv, zv};
    VkFramebufferCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, .renderPass = rp, .attachmentCount = 2, .pAttachments = fv, .width = W, .height = W, .layers = 1};
    VkFramebuffer fb;
    MUST(V(vkCreateFramebuffer)(g_dev, &fi, NULL, &fb));

    VkSamplerCreateInfo sci = {.sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO, .addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, .addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, .addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE};
    VkSampler sm;
    MUST(V(vkCreateSampler)(g_dev, &sci, NULL, &sm));
    VkDescriptorSetLayoutBinding lb = {.binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT};
    VkDescriptorSetLayoutCreateInfo li = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO, .bindingCount = 1, .pBindings = &lb};
    VkDescriptorSetLayout dl;
    MUST(V(vkCreateDescriptorSetLayout)(g_dev, &li, NULL, &dl));
    VkPipelineLayoutCreateInfo pli = {.sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO, .setLayoutCount = 1, .pSetLayouts = &dl};
    VkPipelineLayout pl;
    MUST(V(vkCreatePipelineLayout)(g_dev, &pli, NULL, &pl));
    VkDescriptorPoolSize ps = {VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1};
    VkDescriptorPoolCreateInfo dpi = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO, .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &ps};
    VkDescriptorPool dp;
    MUST(V(vkCreateDescriptorPool)(g_dev, &dpi, NULL, &dp));
    VkDescriptorSetAllocateInfo dai = {.sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO, .descriptorPool = dp, .descriptorSetCount = 1, .pSetLayouts = &dl};
    VkDescriptorSet ds;
    MUST(V(vkAllocateDescriptorSets)(g_dev, &dai, &ds));
    VkDescriptorImageInfo ii = {sm, tv, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL};
    VkWriteDescriptorSet wr = {.sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET, .dstSet = ds, .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
        .pImageInfo = &ii, .pBufferInfo = GARBAGE, .pTexelBufferView = GARBAGE};
    V(vkUpdateDescriptorSets)(g_dev, 1, &wr, 0, NULL);

    /* Two pipelines: the first writes stencil 1, the second draws where it is 1. */
    VkShaderModule vs = shader(tri_vert, sizeof tri_vert), fs = shader(tri_frag, sizeof tri_frag);
    VkPipelineShaderStageCreateInfo st[2] = {
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT, .module = vs, .pName = "main"},
        {.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT, .module = fs, .pName = "main"}};
    VkVertexInputBindingDescription vb = {0, sizeof(Vertex), VK_VERTEX_INPUT_RATE_VERTEX};
    VkVertexInputAttributeDescription va[3] = {{0, 0, VK_FORMAT_R32G32B32_SFLOAT, 0}, {1, 0, VK_FORMAT_R32G32B32A32_SFLOAT, 12}, {2, 0, VK_FORMAT_R32G32_SFLOAT, 28}};
    VkPipelineVertexInputStateCreateInfo vi = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO, .vertexBindingDescriptionCount = 1, .pVertexBindingDescriptions = &vb, .vertexAttributeDescriptionCount = 3, .pVertexAttributeDescriptions = va};
    VkPipelineInputAssemblyStateCreateInfo ia = {.sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO, .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST};
    /* Viewport and scissor are dynamic: these pointers are ignored. */
    VkPipelineViewportStateCreateInfo vp = {.sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO, .viewportCount = 1, .pViewports = GARBAGE, .scissorCount = 1, .pScissors = GARBAGE};
    VkPipelineRasterizationStateCreateInfo rs = {.sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO, .polygonMode = VK_POLYGON_MODE_FILL, .cullMode = VK_CULL_MODE_NONE, .depthBiasEnable = VK_TRUE, .lineWidth = 1};
    VkPipelineMultisampleStateCreateInfo ms = {.sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO, .rasterizationSamples = 1};
    VkPipelineDepthStencilStateCreateInfo zs[2];
    for (int i = 0; i < 2; i++) {
        zs[i] = (VkPipelineDepthStencilStateCreateInfo){.sType = VK_STRUCTURE_TYPE_PIPELINE_DEPTH_STENCIL_STATE_CREATE_INFO, .depthTestEnable = VK_TRUE, .depthWriteEnable = VK_TRUE,
            .depthCompareOp = VK_COMPARE_OP_LESS_OR_EQUAL, .stencilTestEnable = VK_TRUE,
            .front = {VK_STENCIL_OP_KEEP, i ? VK_STENCIL_OP_KEEP : VK_STENCIL_OP_REPLACE, VK_STENCIL_OP_KEEP, i ? VK_COMPARE_OP_EQUAL : VK_COMPARE_OP_ALWAYS, 0, 0xff, 0}};
        zs[i].back = zs[i].front;
    }
    VkPipelineColorBlendAttachmentState ba = {.colorWriteMask = 15};
    VkPipelineColorBlendStateCreateInfo bs = {.sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO, .attachmentCount = 1, .pAttachments = &ba};
    static const VkDynamicState dyn[] = {VK_DYNAMIC_STATE_VIEWPORT, VK_DYNAMIC_STATE_SCISSOR, VK_DYNAMIC_STATE_DEPTH_BIAS, VK_DYNAMIC_STATE_STENCIL_COMPARE_MASK, VK_DYNAMIC_STATE_STENCIL_REFERENCE};
    VkPipelineDynamicStateCreateInfo dy = {.sType = VK_STRUCTURE_TYPE_PIPELINE_DYNAMIC_STATE_CREATE_INFO, .dynamicStateCount = COUNT(dyn), .pDynamicStates = dyn};
    VkGraphicsPipelineCreateInfo gp[2];
    for (int i = 0; i < 2; i++)
        gp[i] = (VkGraphicsPipelineCreateInfo){.sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO, .stageCount = 2, .pStages = st, .pVertexInputState = &vi, .pInputAssemblyState = &ia,
            .pTessellationState = GARBAGE /* no tessellation stage: ignored */, .pViewportState = &vp, .pRasterizationState = &rs, .pMultisampleState = &ms, .pDepthStencilState = &zs[i],
            .pColorBlendState = &bs, .pDynamicState = &dy, .layout = pl, .renderPass = rp, .basePipelineIndex = -1};
    VkPipeline pipe[2];
    MUST(V(vkCreateGraphicsPipelines)(g_dev, VK_NULL_HANDLE, 2, gp, NULL, pipe));
    V(vkDestroyShaderModule)(g_dev, vs, NULL);
    V(vkDestroyShaderModule)(g_dev, fs, NULL);

    /* One buffer: vertices, indices, indirect arguments, texture. Quad over the left half
     * (x -1..0, whole height), triangle over the bottom right of the diagonal, full target. */
    static const Vertex v[7] = {
        {{-1, -1, .5f}, {1, 1, 1, 1}, {0, 0}}, {{0, -1, .5f}, {1, 1, 1, 1}, {1, 0}}, {{0, 1, .5f}, {1, 1, 1, 1}, {1, 1}}, {{-1, 1, .5f}, {1, 1, 1, 1}, {0, 1}},
        {{-1, 1, .25f}, {0, 0, 1, 1}, {.125f, .125f}}, {{1, 1, .25f}, {0, 0, 1, 1}, {.125f, .125f}}, {{1, -1, .25f}, {0, 0, 1, 1}, {.125f, .125f}}};
    static const uint16_t ix[9] = {0, 1, 2, 0, 2, 3, 0, 1, 2};
    static const VkDrawIndexedIndirectCommand ind = {3, 1, 6, 4, 0};
    Buf d = buffer(4096, VK_BUFFER_USAGE_VERTEX_BUFFER_BIT | VK_BUFFER_USAGE_INDEX_BUFFER_BIT | VK_BUFFER_USAGE_INDIRECT_BUFFER_BIT | VK_BUFFER_USAGE_TRANSFER_SRC_BIT, HOST_MEM);
    memcpy(d.p, v, sizeof v);
    memcpy((char *)d.p + 1024, ix, sizeof ix);
    memcpy((char *)d.p + 1536, &ind, sizeof ind);
    /* Texture: 4x4; the top left texel white, the others by position. */
    for (uint32_t i = 0; i < 16; i++) ((uint32_t *)((char *)d.p + 2048))[i] = i ? 0xff000000u | (i % 4 * 80) | (i / 4 * 80) << 8 : 0xffffffffu;
    Buf back = buffer(W * W * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, HOST_MEM);

    VkQueryPoolCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_QUERY_POOL_CREATE_INFO, .queryType = VK_QUERY_TYPE_OCCLUSION, .queryCount = 2};
    VkQueryPool occ, ts;
    MUST(V(vkCreateQueryPool)(g_dev, &qi, NULL, &occ));
    qi.queryType = VK_QUERY_TYPE_TIMESTAMP;
    MUST(V(vkCreateQueryPool)(g_dev, &qi, NULL, &ts));

    VkCommandBuffer c = cmd_begin(g_pool);
    V(vkCmdResetQueryPool)(c, occ, 0, 2);
    V(vkCmdResetQueryPool)(c, ts, 0, 2);
    V(vkCmdWriteTimestamp)(c, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, ts, 0);
    image_barrier(c, ti, VK_IMAGE_LAYOUT_UNDEFINED, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, VK_ACCESS_TRANSFER_WRITE_BIT);
    VkBufferImageCopy up = {.bufferOffset = 2048, .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .imageExtent = {4, 4, 1}};
    V(vkCmdCopyBufferToImage)(c, d.b, ti, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &up);
    image_barrier(c, ti, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_SHADER_READ_BIT);
    VkClearValue cl[2] = {{.color.float32 = {0, 1, 0, 1}}, {.depthStencil = {1, 0}}};
    VkRenderPassBeginInfo rb = {.sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, .renderPass = rp, .framebuffer = fb, .renderArea = {{0, 0}, {W, W}}, .clearValueCount = 2, .pClearValues = cl};
    V(vkCmdBeginRenderPass)(c, &rb, VK_SUBPASS_CONTENTS_INLINE);
    VkViewport view = {0, 0, W, W, 0, 1};
    VkRect2D sc = {{0, 0}, {W, W}};
    VkDeviceSize zero = 0;
    V(vkCmdSetViewport)(c, 0, 1, &view);
    V(vkCmdSetScissor)(c, 0, 1, &sc);
    V(vkCmdSetDepthBias)(c, 0, 0, 0);
    V(vkCmdSetStencilCompareMask)(c, VK_STENCIL_FACE_FRONT_AND_BACK, 0xff);
    V(vkCmdSetStencilReference)(c, VK_STENCIL_FACE_FRONT_AND_BACK, 1);
    V(vkCmdBindDescriptorSets)(c, VK_PIPELINE_BIND_POINT_GRAPHICS, pl, 0, 1, &ds, 0, GARBAGE /* no dynamic offsets */);
    V(vkCmdBindVertexBuffers)(c, 0, 1, &d.b, &zero);
    V(vkCmdBindIndexBuffer)(c, d.b, 1024, VK_INDEX_TYPE_UINT16);
    V(vkCmdBindPipeline)(c, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe[0]);
    VkQueryControlFlags prec = want.occlusionQueryPrecise ? VK_QUERY_CONTROL_PRECISE_BIT : 0;
    V(vkCmdBeginQuery)(c, occ, 0, prec);
    V(vkCmdDrawIndexed)(c, 6, 1, 0, 0, 0);
    V(vkCmdEndQuery)(c, occ, 0);
    V(vkCmdBindPipeline)(c, VK_PIPELINE_BIND_POINT_GRAPHICS, pipe[1]);
    sc.extent.height = 48; /* cuts the triangle's last 16 rows */
    V(vkCmdSetScissor)(c, 0, 1, &sc);
    V(vkCmdBeginQuery)(c, occ, 1, prec);
    V(vkCmdDrawIndexedIndirect)(c, d.b, 1536, 1, sizeof ind);
    V(vkCmdEndQuery)(c, occ, 1);
    V(vkCmdEndRenderPass)(c);
    VkBufferImageCopy down = {.imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .imageExtent = {W, W, 1}};
    V(vkCmdCopyImageToBuffer)(c, ci, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, back.b, 1, &down);
    barrier(c, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT);
    V(vkCmdWriteTimestamp)(c, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, ts, 1);
    cmd_run(g_pool, c);

    const uint32_t *p = back.p; /* 0xAARRGGBB */
    CHECK(px(p, 40, 10) == 0xff00ff00, "right half keeps the clear colour: %x", px(p, 40, 10));
    CHECK(px(p, 60, 60) == 0xff00ff00, "the triangle is stopped by stencil: %x", px(p, 60, 60));
    CHECK(px(p, 2, 2) == 0xffffffff, "the first texel is white: %x", px(p, 2, 2));
    CHECK(px(p, 31, 2) == 0xfff00000, "the top right texel is red 240: %x", px(p, 31, 2));
    CHECK(px(p, 2, 56) == 0xff00f000, "the bottom left texel is green 240: %x", px(p, 2, 56));
    CHECK(px(p, 28, 44) == 0xff0000ff, "the triangle is blue: %x", px(p, 28, 44));
    CHECK(px(p, 28, 50) == 0xfff0f000, "below the scissor the quad shows: %x", px(p, 28, 50));
    say("image hash %x\n", hash(p, W * W * 4));
    uint64_t n[2] = {0}, t[2] = {0};
    MUST(V(vkGetQueryPoolResults)(g_dev, occ, 0, 2, sizeof n, n, 8, VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT));
    if (prec) CHECK((uint32_t)n[0] == W * W / 2, "the quad has %u samples", (uint32_t)n[0]);
    say("samples %u %u\n", !!n[0] * (prec ? (uint32_t)n[0] : 1), !!n[1] * (prec ? (uint32_t)n[1] : 1));
    MUST(V(vkGetQueryPoolResults)(g_dev, ts, 0, 2, sizeof t, t, 8, VK_QUERY_RESULT_64_BIT | VK_QUERY_RESULT_WAIT_BIT));
    CHECK(t[0] && t[1] >= t[0], "the second timestamp is not earlier");
#ifndef _WIN32
    if (getenv("VT_SAVE")) { /* look at it: VT_SAVE=1 triangle writes triangle.bgra, 64x64 */
        extern int creat(const char *, unsigned);
        int f = creat("/tmp/claude-1000/vkt/triangle.bgra", 0644);
        if (write(f, p, W * W * 4) < 0) say("not saved\n");
    }
#endif
    drop(&d); drop(&back);
    V(vkDestroyQueryPool)(g_dev, occ, NULL);
    V(vkDestroyQueryPool)(g_dev, ts, NULL);
    V(vkDestroyPipeline)(g_dev, pipe[0], NULL);
    V(vkDestroyPipeline)(g_dev, pipe[1], NULL);
    V(vkDestroyDescriptorPool)(g_dev, dp, NULL);
    V(vkDestroyPipelineLayout)(g_dev, pl, NULL);
    V(vkDestroyDescriptorSetLayout)(g_dev, dl, NULL);
    vkDestroySampler(g_dev, sm, NULL); /* not one of DOOM's */
    V(vkDestroyFramebuffer)(g_dev, fb, NULL);
    V(vkDestroyRenderPass)(g_dev, rp, NULL);
    VkImage im[3] = {ci, zi, ti};
    VkImageView iv[3] = {cv, zv, tv};
    VkDeviceMemory mm[3] = {cm, zm, tm};
    for (int i = 0; i < 3; i++) {
        V(vkDestroyImageView)(g_dev, iv[i], NULL);
        V(vkDestroyImage)(g_dev, im[i], NULL);
        V(vkFreeMemory)(g_dev, mm[i], NULL);
    }
    close_all();
}
VT_MAIN(test)
