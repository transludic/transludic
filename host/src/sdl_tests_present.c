/* SPDX-License-Identifier: Apache-2.0
 * For sdl_tests_window.rs: Vulkan on an X11 window it is given, all of it made and taken down in
 * one call, and a look at what the X server has in the window. */
#include <X11/Xlib.h>
#include <X11/Xutil.h>
#include <stdint.h>
#include <unistd.h>
#include <vulkan/vulkan.h>
#include <vulkan/vulkan_xlib.h>

#define TRY(call) do { VkResult r_ = (call); if (r_ != VK_SUCCESS) return r_; } while (0)
#define NEED(cond) do { if (!(cond)) return __LINE__; } while (0)

uint32_t pixel(void *display, uint64_t window);

/* Three frames of the colour 0xrrggbb. 0, or the VkResult or the line that failed. */
int present(void *display, uint64_t window, uint32_t rgb) {
    const char *ie[] = {"VK_KHR_surface", "VK_KHR_xlib_surface"}, *de[] = {"VK_KHR_swapchain"};
    VkInstanceCreateInfo ici = {.sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO, .enabledExtensionCount = 2, .ppEnabledExtensionNames = ie};
    VkInstance inst;
    TRY(vkCreateInstance(&ici, 0, &inst));
    uint32_t n = 1;
    VkPhysicalDevice pd;
    VkResult r = vkEnumeratePhysicalDevices(inst, &n, &pd);
    NEED((r == VK_SUCCESS || r == VK_INCOMPLETE) && n == 1);
    VkXlibSurfaceCreateInfoKHR sci = {.sType = VK_STRUCTURE_TYPE_XLIB_SURFACE_CREATE_INFO_KHR, .dpy = display, .window = window};
    VkSurfaceKHR surf;
    TRY(vkCreateXlibSurfaceKHR(inst, &sci, 0, &surf));

    VkQueueFamilyProperties q[16];
    uint32_t nq = 16, fam = 0;
    vkGetPhysicalDeviceQueueFamilyProperties(pd, &nq, q);
    for (; fam < nq; fam++) {
        VkBool32 can = 0;
        TRY(vkGetPhysicalDeviceSurfaceSupportKHR(pd, fam, surf, &can));
        if (can && (q[fam].queueFlags & VK_QUEUE_GRAPHICS_BIT)) break;
    }
    NEED(fam < nq);
    float prio = 1;
    VkDeviceQueueCreateInfo qi = {.sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO, .queueFamilyIndex = fam, .queueCount = 1, .pQueuePriorities = &prio};
    VkDeviceCreateInfo di = {.sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO, .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi, .enabledExtensionCount = 1, .ppEnabledExtensionNames = de};
    VkDevice dev;
    TRY(vkCreateDevice(pd, &di, 0, &dev));
    VkQueue queue;
    vkGetDeviceQueue(dev, fam, 0, &queue);

    VkSurfaceCapabilitiesKHR c;
    TRY(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(pd, surf, &c));
    XWindowAttributes a;
    NEED(XGetWindowAttributes(display, window, &a));
    NEED(c.currentExtent.width == (uint32_t)a.width && c.currentExtent.height == (uint32_t)a.height);
    NEED(c.supportedUsageFlags & VK_IMAGE_USAGE_TRANSFER_DST_BIT);
    VkSurfaceFormatKHR sf[32];
    uint32_t nf = 32, f = 0;
    r = vkGetPhysicalDeviceSurfaceFormatsKHR(pd, surf, &nf, sf);
    NEED(r == VK_SUCCESS || r == VK_INCOMPLETE);
    while (f < nf && sf[f].format != VK_FORMAT_B8G8R8A8_UNORM) f++;
    NEED(f < nf);
    VkSwapchainCreateInfoKHR ci = {.sType = VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR, .surface = surf, .minImageCount = c.minImageCount < 2 ? 2 : c.minImageCount,
        .imageFormat = sf[f].format, .imageColorSpace = sf[f].colorSpace, .imageExtent = c.currentExtent, .imageArrayLayers = 1, .imageUsage = VK_IMAGE_USAGE_TRANSFER_DST_BIT,
        .preTransform = c.currentTransform, .compositeAlpha = VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR, .presentMode = VK_PRESENT_MODE_FIFO_KHR, .clipped = 1};
    VkSwapchainKHR swap;
    TRY(vkCreateSwapchainKHR(dev, &ci, 0, &swap));
    VkImage img[16];
    uint32_t ni = 16;
    TRY(vkGetSwapchainImagesKHR(dev, swap, &ni, img));

    VkCommandPoolCreateInfo pi = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .queueFamilyIndex = fam};
    VkCommandPool pool;
    TRY(vkCreateCommandPool(dev, &pi, 0, &pool));
    VkSemaphoreCreateInfo se = {.sType = VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    VkSemaphore got, drawn;
    TRY(vkCreateSemaphore(dev, &se, 0, &got));
    TRY(vkCreateSemaphore(dev, &se, 0, &drawn));
    VkClearColorValue colour = {.float32 = {(rgb >> 16 & 255) / 255.f, (rgb >> 8 & 255) / 255.f, (rgb & 255) / 255.f, 1}};
    VkImageSubresourceRange all = {VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1};
    for (int frame = 0; frame < 3; frame++) {
        uint32_t i;
        TRY(vkAcquireNextImageKHR(dev, swap, UINT64_MAX, got, 0, &i));
        VkCommandBufferAllocateInfo ca = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = pool, .commandBufferCount = 1};
        VkCommandBuffer cb;
        TRY(vkAllocateCommandBuffers(dev, &ca, &cb));
        VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
        TRY(vkBeginCommandBuffer(cb, &bi));
        VkImageMemoryBarrier b = {.sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER, .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .image = img[i], .subresourceRange = all};
        vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT, 0, 0, 0, 0, 0, 1, &b);
        vkCmdClearColorImage(cb, img[i], VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, &colour, 1, &all);
        b.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
        b.dstAccessMask = 0;
        b.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
        b.newLayout = VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT, 0, 0, 0, 0, 0, 1, &b);
        TRY(vkEndCommandBuffer(cb));
        VkPipelineStageFlags at = VK_PIPELINE_STAGE_TRANSFER_BIT;
        VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .waitSemaphoreCount = 1, .pWaitSemaphores = &got, .pWaitDstStageMask = &at,
            .commandBufferCount = 1, .pCommandBuffers = &cb, .signalSemaphoreCount = 1, .pSignalSemaphores = &drawn};
        TRY(vkQueueSubmit(queue, 1, &si, 0));
        VkPresentInfoKHR p = {.sType = VK_STRUCTURE_TYPE_PRESENT_INFO_KHR, .waitSemaphoreCount = 1, .pWaitSemaphores = &drawn, .swapchainCount = 1, .pSwapchains = &swap, .pImageIndices = &i};
        TRY(vkQueuePresentKHR(queue, &p));
        TRY(vkQueueWaitIdle(queue));
    }
    /* A software driver's own thread puts the picture up, and a swapchain destroyed before that may
     * take it along: until the window shows it, but no longer than 5 s. */
    for (int n = 0; n < 500 && pixel(display, window) != rgb; n++) usleep(10000);
    vkDestroySemaphore(dev, got, 0);
    vkDestroySemaphore(dev, drawn, 0);
    vkDestroyCommandPool(dev, pool, 0);
    vkDestroySwapchainKHR(dev, swap, 0);
    vkDestroyDevice(dev, 0);
    vkDestroySurfaceKHR(inst, surf, 0);
    vkDestroyInstance(inst, 0);
    return 0;
}

/* The top left pixel, 0xrrggbb. */
uint32_t pixel(void *display, uint64_t window) {
    XSync(display, 0);
    XImage *i = XGetImage(display, window, 0, 0, 1, 1, AllPlanes, ZPixmap);
    if (!i) return ~0u;
    uint32_t p = (uint32_t)XGetPixel(i, 0, 0) & 0xffffff;
    XDestroyImage(i);
    return p;
}
