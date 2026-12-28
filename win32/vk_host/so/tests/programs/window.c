/* A window with a swapchain: clear, copy the picture out, present; every present mode; resize;
 * minimise and restore; a surface made and used on another thread; everything taken down twice.
 * Lines starting with "ok" are the specification's promises. Lines starting with "host" depend
 * on the window system, and only the same system's native run is comparable. */
#include "vt_window.h"
#define DEPTH 2u /* frames in flight */
static VkSurfaceKHR g_surf;
static VkSwapchainKHR g_swap;
static VkFormat g_fmt;
static VkImage g_img[16];
static VkImageView g_view[16];
static VkFramebuffer g_fb[16];
static VkRenderPass g_rp;
static uint32_t g_n, g_ew, g_eh;
static int g_copy;
static VkSemaphore g_got[DEPTH], g_drawn[16];
static VkFence g_fence[DEPTH];
static VkCommandBuffer g_cb[DEPTH];
static Buf g_back;

static VkSurfaceCapabilitiesKHR caps(void) {
    VkSurfaceCapabilitiesKHR c;
    MUST(V(vkGetPhysicalDeviceSurfaceCapabilitiesKHR)(g_pd, g_surf, &c));
    return c;
}
/* Win32: minImageExtent, maxImageExtent and currentExtent always equal the window's size. */
static void check_size(const char *when) {
    uint32_t w, h;
    win_size(&w, &h);
    VkSurfaceCapabilitiesKHR c = caps();
    if (win_kind() == 'w')
        CHECK(c.currentExtent.width == w && c.currentExtent.height == h && c.minImageExtent.width == w && c.minImageExtent.height == h && c.maxImageExtent.width == w && c.maxImageExtent.height == h,
              "%s: current, smallest and largest extent are the client area %ux%u (current %ux%u)", when, w, h, c.currentExtent.width, c.currentExtent.height);
    else if (win_kind() == 'x')
        CHECK(c.currentExtent.width == w && c.currentExtent.height == h, "%s: current extent is the window's %ux%u", when, w, h);
}
static void swap_open(VkPresentModeKHR mode) {
    VkSurfaceCapabilitiesKHR c = caps();
    uint32_t w, h, want = c.minImageCount < 2 ? 2 : c.minImageCount;
    win_size(&w, &h);
    if (c.currentExtent.width != 0xffffffffu) { w = c.currentExtent.width; h = c.currentExtent.height; }
    g_copy = !!(c.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_SRC_BIT);
    VkSwapchainKHR old = g_swap;
    VkSwapchainCreateInfoKHR ci = {.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = g_surf, .minImageCount = want, .imageFormat = g_fmt, .imageColorSpace = VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
        .imageExtent = {w, h}, .imageArrayLayers = 1, .imageUsage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | (g_copy ? VK_IMAGE_USAGE_TRANSFER_SRC_BIT : 0), .pQueueFamilyIndices = GARBAGE,
        .preTransform = c.currentTransform, .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, .presentMode = mode, .clipped = VK_TRUE, .oldSwapchain = old};
    MUST(V(vkCreateSwapchainKHR)(g_dev, &ci, NULL, &g_swap));
    if (old) V(vkDestroySwapchainKHR)(g_dev, old, NULL);
    g_n = 0;
    MUST(V(vkGetSwapchainImagesKHR)(g_dev, g_swap, &g_n, NULL));
    if (g_n > COUNT(g_img)) g_n = COUNT(g_img);
    MUST(V(vkGetSwapchainImagesKHR)(g_dev, g_swap, &g_n, g_img));
    if (g_n < want) CHECK(0, "at least the images asked for");
    g_ew = w; g_eh = h;
    for (uint32_t i = 0; i < g_n; i++) {
        VkImageViewCreateInfo vi = {.sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO, .image = g_img[i], .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = g_fmt, .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
        MUST(V(vkCreateImageView)(g_dev, &vi, NULL, &g_view[i]));
        VkFramebufferCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO, .renderPass = g_rp, .attachmentCount = 1, .pAttachments = &g_view[i], .width = w, .height = h, .layers = 1};
        MUST(V(vkCreateFramebuffer)(g_dev, &fi, NULL, &g_fb[i]));
    }
}
static void views_close(void) {
    MUST(V(vkDeviceWaitIdle)(g_dev));
    for (uint32_t i = 0; i < g_n; i++) {
        V(vkDestroyFramebuffer)(g_dev, g_fb[i], NULL);
        V(vkDestroyImageView)(g_dev, g_view[i], NULL);
    }
    g_n = 0;
}
/* n frames, each its own colour; the picture is copied out before the present and checked.
 * Returns the first result that isn't success or "suboptimal". */
static VkResult frames(uint32_t n, uint32_t *wrong) {
    for (uint32_t f = 0; f < n; f++) {
        uint32_t s = f % DEPTH, i = ~0u;
        MUST(V(vkWaitForFences)(g_dev, 1, &g_fence[s], VK_TRUE, UINT64_MAX));
        VkResult r = V(vkAcquireNextImageKHR)(g_dev, g_swap, UINT64_MAX, g_got[s], VK_NULL_HANDLE, &i);
        if (r && r != VK_SUBOPTIMAL_KHR) return r;
        if (i >= g_n) { CHECK(0, "image index %u of %u", i, g_n); return VK_ERROR_UNKNOWN; }
        MUST(V(vkResetFences)(g_dev, 1, &g_fence[s]));
        VkCommandBuffer c = g_cb[s];
        VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
        MUST(V(vkBeginCommandBuffer)(c, &bi));
        VkClearValue cl = {.color.float32 = {f & 1 ? 1.f : 0.f, f & 2 ? 1.f : 0.f, f & 4 ? 1.f : 0.f, 1}};
        VkRenderPassBeginInfo rb = {.sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO, .renderPass = g_rp, .framebuffer = g_fb[i], .renderArea = {{0, 0}, {g_ew, g_eh}}, .clearValueCount = 1, .pClearValues = &cl};
        V(vkCmdBeginRenderPass)(c, &rb, VK_SUBPASS_CONTENTS_INLINE);
        V(vkCmdEndRenderPass)(c);
        VkImageMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, .oldLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .image = g_img[i], .subresourceRange = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1}};
        VkPipelineStageFlags from = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
        if (g_copy) {
            b.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
            b.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
            V(vkCmdPipelineBarrier)(c, from, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, NULL, 0, NULL, 1, &b);
            /* the last pixel */
            VkBufferImageCopy bc = {.bufferOffset = s * 4, .imageSubresource = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1}, .imageOffset = {(int32_t)g_ew - 1, (int32_t)g_eh - 1, 0}, .imageExtent = {1, 1, 1}};
            V(vkCmdCopyImageToBuffer)(c, g_img[i], VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, g_back.b, 1, &bc);
            barrier(c, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT);
            b.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
            b.srcAccessMask = 0;
            from = VK_PIPELINE_STAGE_TRANSFER_BIT;
        }
        b.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        b.dstAccessMask = 0;
        V(vkCmdPipelineBarrier)(c, from, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, NULL, 0, NULL, 1, &b);
        MUST(V(vkEndCommandBuffer)(c));
        VkPipelineStageFlags at = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
        VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .waitSemaphoreCount = 1, .pWaitSemaphores = &g_got[s], .pWaitDstStageMask = &at, .commandBufferCount = 1, .pCommandBuffers = &c,
            .signalSemaphoreCount = 1, .pSignalSemaphores = &g_drawn[i]};
        MUST(V(vkQueueSubmit)(g_queue, 1, &si, g_fence[s]));
        VkResult each = VK_ERROR_UNKNOWN;
        VkPresentInfoKHR pi = {.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, .waitSemaphoreCount = 1, .pWaitSemaphores = &g_drawn[i], .swapchainCount = 1, .pSwapchains = &g_swap, .pImageIndices = &i, .pResults = &each};
        r = V(vkQueuePresentKHR)(g_queue, &pi);
        if (each != r) CHECK(0, "the result per swapchain %d is the call's %d", (int)each, (int)r);
        if (r && r != VK_SUBOPTIMAL_KHR) return r;
        if (g_copy) {
            MUST(V(vkWaitForFences)(g_dev, 1, &g_fence[s], VK_TRUE, UINT64_MAX));
            uint32_t want = 0xff000000u | (f & 1 ? 0xff0000u : 0) | (f & 2 ? 0xff00u : 0) | (f & 4 ? 0xffu : 0); /* BGRA */
            *wrong += ((uint32_t *)g_back.p)[s] != want;
        }
        win_pump();
    }
    return VK_SUCCESS;
}
static void mode_run(VkPresentModeKHR m) {
    swap_open(m);
    uint32_t wrong = 0;
    VkResult r = frames(24, &wrong);
    CHECK(!r && !wrong, "present mode %d: 24 frames, result %d, %u wrong pictures", (int)m, (int)r, wrong);
    views_close();
}
static volatile VkResult g_other;
static void other_surface(void *p) { (void)p; g_other = win_surface(g_inst, &g_surf); }

static void once(int round) {
    const char *ie[] = {VK_KHR_SURFACE_EXTENSION_NAME, WIN_EXT}, *de[] = {VK_KHR_SWAPCHAIN_EXTENSION_NAME};
    win_open(320, 240);
    open_instance(2, ie);
    if (round == 0) MUST(win_surface(g_inst, &g_surf));
    else { /* On another thread, while this one only waits and pumps nothing. */
        ThreadArg a = {other_surface, 0};
        thread_join(thread_start(&a));
        CHECK(!g_other, "a surface made on another thread: %d", (int)g_other);
        MUST(g_other);
    }
    open_device(NULL, 1, de);
    VkBool32 can = 0;
    MUST(V(vkGetPhysicalDeviceSurfaceSupportKHR)(g_pd, g_fam, g_surf, &can));
    CHECK(can == VK_TRUE, "the graphics queue can present");
    VkSurfaceFormatKHR sf[32];
    uint32_t n = 0;
    MUST(V(vkGetPhysicalDeviceSurfaceFormatsKHR)(g_pd, g_surf, &n, NULL));
    if (n > COUNT(sf)) n = COUNT(sf);
    VkResult r = V(vkGetPhysicalDeviceSurfaceFormatsKHR)(g_pd, g_surf, &n, sf);
    g_fmt = VK_FORMAT_UNDEFINED;
    for (uint32_t i = 0; i < n; i++) if (sf[i].format == VK_FORMAT_B8G8R8A8_UNORM && sf[i].colorSpace == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR) g_fmt = sf[i].format;
    CHECK((!r || r == VK_INCOMPLETE) && g_fmt, "B8G8R8A8_UNORM is offered (DOOM needs it)");
    if (!g_fmt) done();
    VkPresentModeKHR pm[16];
    uint32_t np = COUNT(pm);
    MUST(V(vkGetPhysicalDeviceSurfacePresentModesKHR)(g_pd, g_surf, &np, pm));
    int fifo = 0;
    for (uint32_t i = 0; i < np; i++) fifo |= pm[i] == VK_PRESENT_MODE_FIFO_KHR;
    CHECK(fifo, "FIFO is always offered");
    VkSurfaceCapabilitiesKHR c = caps();
    say("host images %u to %u, %u present modes\n", c.minImageCount, c.maxImageCount, np);
    CHECK(c.supportedUsageFlags & VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT, "colour attachment usage is offered");
    check_size("at first");

    VkAttachmentDescription at = {.format = g_fmt, .samples = 1, .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE, .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE,
        .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE, .finalLayout = VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkAttachmentReference cr = {0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL};
    VkSubpassDescription sp = {.pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS, .colorAttachmentCount = 1, .pColorAttachments = &cr};
    VkSubpassDependency dep = {.srcSubpass = VK_SUBPASS_EXTERNAL, .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT};
    VkRenderPassCreateInfo ri = {.sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO, .attachmentCount = 1, .pAttachments = &at, .subpassCount = 1, .pSubpasses = &sp, .dependencyCount = 1, .pDependencies = &dep};
    MUST(V(vkCreateRenderPass)(g_dev, &ri, NULL, &g_rp));
    VkSemaphoreCreateInfo se = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    VkFenceCreateInfo fe = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO, .flags = VK_FENCE_CREATE_SIGNALED_BIT};
    VkCommandBufferAllocateInfo ca = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = g_pool, .commandBufferCount = DEPTH};
    MUST(V(vkAllocateCommandBuffers)(g_dev, &ca, g_cb));
    for (uint32_t i = 0; i < DEPTH; i++) { MUST(V(vkCreateSemaphore)(g_dev, &se, NULL, &g_got[i])); MUST(V(vkCreateFence)(g_dev, &fe, NULL, &g_fence[i])); }
    for (uint32_t i = 0; i < COUNT(g_drawn); i++) MUST(V(vkCreateSemaphore)(g_dev, &se, NULL, &g_drawn[i]));
    g_back = buffer(DEPTH * 4, VK_BUFFER_USAGE_TRANSFER_DST_BIT, HOST_MEM);

    for (uint32_t i = 0; i < np; i++)
        if (pm[i] <= VK_PRESENT_MODE_FIFO_RELAXED_KHR) mode_run(pm[i]);

    /* Resize with a swapchain in use. The old one may still work ("suboptimal"), or be out of
     * date; both are allowed. A new one must work. */
    swap_open(VK_PRESENT_MODE_FIFO_KHR);
    uint32_t wrong = 0;
    MUST(frames(3, &wrong));
    win_resize(400, 300);
    check_size("resized");
    r = frames(1, &wrong);
    CHECK(!r || r == VK_ERROR_OUT_OF_DATE_KHR, "the old swapchain after the resize: works or is out of date");
    say("host result after the resize %d\n", (int)r);
    views_close();
    if (r) { /* the acquire semaphores may be left signalled: new ones */
        for (uint32_t i = 0; i < DEPTH; i++) { V(vkDestroySemaphore)(g_dev, g_got[i], NULL); MUST(V(vkCreateSemaphore)(g_dev, &se, NULL, &g_got[i])); }
    }
    swap_open(VK_PRESENT_MODE_FIFO_KHR);
    CHECK(win_kind() == 'h' || (g_ew == 400 && g_eh == 300), "the new swapchain is 400x300");
    r = frames(8, &wrong);
    CHECK(!r && !wrong, "frames after the resize: result %d, %u wrong pictures", (int)r, wrong);
    views_close();
    if (win_minimise(1)) { /* Windows only: extent 0x0, no swapchain possible until restored */
        c = caps();
        CHECK(c.currentExtent.width == 0 && c.currentExtent.height == 0, "minimised: the extent is %ux%u", c.currentExtent.width, c.currentExtent.height);
        win_minimise(0);
        check_size("restored");
        swap_open(VK_PRESENT_MODE_FIFO_KHR);
        r = frames(8, &wrong);
        CHECK(!r && !wrong, "frames after restoring: result %d, %u wrong pictures", (int)r, wrong);
        views_close();
    }

    V(vkDestroySwapchainKHR)(g_dev, g_swap, NULL);
    g_swap = VK_NULL_HANDLE;
    drop(&g_back);
    for (uint32_t i = 0; i < DEPTH; i++) { V(vkDestroySemaphore)(g_dev, g_got[i], NULL); V(vkDestroyFence)(g_dev, g_fence[i], NULL); }
    for (uint32_t i = 0; i < COUNT(g_drawn); i++) V(vkDestroySemaphore)(g_dev, g_drawn[i], NULL);
    V(vkDestroyRenderPass)(g_dev, g_rp, NULL);
    MUST(V(vkDeviceWaitIdle)(g_dev));
    V(vkDestroyCommandPool)(g_dev, g_pool, NULL);
    V(vkDestroyDevice)(g_dev, NULL);
    vkDestroySurfaceKHR(g_inst, g_surf, NULL); /* not one of DOOM's */
    V(vkDestroyInstance)(g_inst, NULL);
    win_close();
}
static void test(void) { once(0); once(1); }
VT_MAIN(test)
