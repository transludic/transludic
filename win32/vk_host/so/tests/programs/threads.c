/* Eight threads record at the same time, each into its own command pool, with its own mapped
 * memory. First the main thread submits all eight command buffers together; then every thread
 * submits for itself (the queue guarded by a lock, as the specification demands) and waits for
 * its own fence while the others go on recording. */
#include "vt.h"
#define THREADS 8u
#define COPIES 512u
#define ROUNDS 20u
typedef struct { uint32_t id, bad; VkResult r; VkCommandPool pool; VkCommandBuffer cb; Buf up, down; VkFence fence; } Job;
static Job job[THREADS];
static volatile int queue_lock;
static void lock(void) { while (__atomic_exchange_n(&queue_lock, 1, __ATOMIC_ACQUIRE)) vt_sleep(0); }
static void unlock(void) { __atomic_store_n(&queue_lock, 0, __ATOMIC_RELEASE); }

static uint32_t value(uint32_t id, uint32_t round, uint32_t i) { return (id + 1) << 24 | round << 16 | i; }

/* Many small commands: every copy moves one 64-byte piece to its mirrored place. The begin
 * resets the command buffer (the pool allows that). */
static void record(Job *j, uint32_t round) {
    for (uint32_t i = 0; i < COPIES * 16; i++) ((uint32_t *)j->up.p)[i] = value(j->id, round, i);
    VkCommandBufferBeginInfo bi = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO, .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT, .pInheritanceInfo = GARBAGE};
    if ((j->r = V(vkBeginCommandBuffer)(j->cb, &bi))) return;
    for (uint32_t c = 0; c < COPIES; c++) {
        VkBufferCopy bc = {c * 64, (COPIES - 1 - c) * 64, 64};
        V(vkCmdCopyBuffer)(j->cb, j->up.b, j->down.b, 1, &bc);
    }
    barrier(j->cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT, VK_ACCESS_TRANSFER_WRITE_BIT, VK_ACCESS_HOST_READ_BIT);
    j->r = V(vkEndCommandBuffer)(j->cb);
}
static void check(Job *j, uint32_t round) {
    for (uint32_t c = 0; c < COPIES; c++)
        for (uint32_t i = 0; i < 16; i++)
            j->bad += ((uint32_t *)j->down.p)[(COPIES - 1 - c) * 16 + i] != value(j->id, round, c * 16 + i);
}
static uint32_t g_round;
static void record_once(void *p) { record(p, g_round); }
static void own_way(void *p) {
    Job *j = p;
    for (uint32_t r = 0; r < ROUNDS && !j->r; r++) {
        record(j, r);
        if (j->r) return;
        VkSubmitInfo si = {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &j->cb};
        lock();
        j->r = V(vkQueueSubmit)(g_queue, 1, &si, j->fence);
        unlock();
        if (j->r || (j->r = V(vkWaitForFences)(g_dev, 1, &j->fence, VK_TRUE, UINT64_MAX)) || (j->r = V(vkResetFences)(g_dev, 1, &j->fence))) return;
        check(j, r);
    }
}
static void run(void (*f)(void *)) {
    Thread t[THREADS];
    ThreadArg a[THREADS];
    for (uint32_t i = 0; i < THREADS; i++) { a[i] = (ThreadArg){f, &job[i]}; t[i] = thread_start(&a[i]); }
    for (uint32_t i = 0; i < THREADS; i++) thread_join(t[i]);
}
static void report(const char *what) {
    uint32_t bad = 0;
    int err = 0;
    for (uint32_t i = 0; i < THREADS; i++) { bad += job[i].bad; if (job[i].r) err = (int)job[i].r; job[i].bad = 0; }
    CHECK(!bad && !err, "%s: %u wrong words, error %d", what, bad, err);
}
static void test(void) {
    open_instance(0, NULL);
    open_device(NULL, 0, NULL);
    for (uint32_t i = 0; i < THREADS; i++) {
        Job *j = &job[i];
        j->id = i;
        VkCommandPoolCreateInfo pi = {.sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO, .flags = VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT, .queueFamilyIndex = g_fam};
        MUST(V(vkCreateCommandPool)(g_dev, &pi, NULL, &j->pool));
        VkCommandBufferAllocateInfo ai = {.sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO, .commandPool = j->pool, .commandBufferCount = 1};
        MUST(V(vkAllocateCommandBuffers)(g_dev, &ai, &j->cb));
        VkFenceCreateInfo fi = {.sType = VK_STRUCTURE_TYPE_FENCE_CREATE_INFO};
        MUST(V(vkCreateFence)(g_dev, &fi, NULL, &j->fence));
        j->up = buffer(COPIES * 64, VK_BUFFER_USAGE_TRANSFER_SRC_BIT, HOST_MEM);
        j->down = buffer(COPIES * 64, VK_BUFFER_USAGE_TRANSFER_DST_BIT, HOST_MEM);
    }
    for (g_round = 0; g_round < ROUNDS; g_round++) {
        run(record_once);
        VkCommandBuffer all[THREADS];
        for (uint32_t i = 0; i < THREADS; i++) { MUST(job[i].r); all[i] = job[i].cb; }
        /* Two submits in one call, four command buffers each. */
        VkSubmitInfo si[2] = {{.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 4, .pCommandBuffers = all},
                              {.sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 4, .pCommandBuffers = all + 4}};
        MUST(V(vkQueueSubmit)(g_queue, 2, si, job[0].fence));
        MUST(V(vkWaitForFences)(g_dev, 1, &job[0].fence, VK_TRUE, UINT64_MAX));
        MUST(V(vkResetFences)(g_dev, 1, &job[0].fence));
        for (uint32_t i = 0; i < THREADS; i++) check(&job[i], g_round);
    }
    report("eight threads record, one submits");
    run(own_way);
    report("eight threads record, submit and wait");
    for (uint32_t i = 0; i < THREADS; i++) {
        drop(&job[i].up); drop(&job[i].down);
        V(vkDestroyFence)(g_dev, job[i].fence, NULL);
        V(vkFreeCommandBuffers)(g_dev, job[i].pool, 1, &job[i].cb);
        V(vkDestroyCommandPool)(g_dev, job[i].pool, NULL);
    }
    close_all();
}
VT_MAIN(test)
