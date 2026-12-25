/*
 * A stand-in for a graphics driver that shares one lock between OpenGL and Vulkan, as NVIDIA's does, for
 * start-check.ts. Preloaded, its eglInitialize holds the lock on mpv's render thread; loaded as a Vulkan layer
 * too, the calls that hand a window to the GPU take the same lock, and vkCreateDevice is held. A hold lasts at
 * least SLOW_EGL_MS or SLOW_VULKAN_MS (unset or 0: none) and until the file SLOW_RELEASE_FILE names exists,
 * up to a cap.
 *
 * Build: cc -shared -fPIC -O2 -Wall -Wextra -o slow-driver.so slow-driver.c -ldl -lpthread
 */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <errno.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/prctl.h>
#include <time.h>
#include <unistd.h>
#include <vulkan/vk_layer.h>
#include <vulkan/vulkan.h>

/* Only what the loader and the dynamic linker look up may be visible: preloaded, an exported
 * vkGetInstanceProcAddr would replace the loader's. */
#define EXPORT __attribute__((visibility("default")))

/* The app leaves a native start behind after 8 s, so mpv's thread is let go before that. */
#define EGL_CAP_MS 7000
#define VULKAN_CAP_MS 20000

/* Recursive, so a driver that reaches Vulkan from inside eglInitialize (zink) can't deadlock on itself. */
static pthread_mutex_t driver = PTHREAD_RECURSIVE_MUTEX_INITIALIZER_NP;

static long env_ms(const char *name) {
    const char *value = getenv(name);
    return value ? strtol(value, NULL, 10) : 0;
}

static void sleep_ms(long ms) {
    struct timespec left = {.tv_sec = ms / 1000, .tv_nsec = (ms % 1000) * 1000000L};
    while (nanosleep(&left, &left) != 0 && errno == EINTR) {
    }
}

static long long now_ms(void) {
    struct timespec now;
    clock_gettime(CLOCK_MONOTONIC, &now);
    return now.tv_sec * 1000LL + now.tv_nsec / 1000000;
}

/* Waits out a hold and returns the line to print once the held call is done, which says what ended it. */
static const char *hold(long ms, long cap_ms) {
    const char *release = getenv("SLOW_RELEASE_FILE");
    long long started = now_ms();
    for (;;) {
        long long held = now_ms() - started;
        if (held >= cap_ms) {
            return "slow-driver: released at the cap\n";
        }
        if (held >= ms && (!release || access(release, F_OK) == 0)) {
            return "slow-driver: released\n";
        }
        sleep_ms(20);
    }
}

/* EGL's own types, so only the Vulkan headers are needed. */
typedef unsigned int (*egl_initialize_fn)(void *display, int32_t *major, int32_t *minor);

EXPORT unsigned int eglInitialize(void *display, int32_t *major, int32_t *minor) {
    static atomic_bool delayed;
    egl_initialize_fn real = (egl_initialize_fn)dlsym(RTLD_NEXT, "eglInitialize");
    if (!real) {
        fprintf(stderr, "slow-driver: there is no eglInitialize to pass on to\n");
        return 0;
    }
    long ms = env_ms("SLOW_EGL_MS");
    char thread[16] = {0};
    if (ms <= 0 || prctl(PR_GET_NAME, thread) != 0 || strcmp(thread, "mpv-render") != 0 || atomic_exchange(&delayed, true)) {
        return real(display, major, minor);
    }
    pthread_mutex_lock(&driver);
    fprintf(stderr, "slow-driver: mpv-render holds the driver for at least %ld ms\n", ms);
    const char *released = hold(ms, EGL_CAP_MS);
    unsigned int ok = real(display, major, minor);
    fputs(released, stderr);
    pthread_mutex_unlock(&driver);
    return ok;
}

/* What the layer passes on to, by dispatch pointer: physical devices share their instance's. */
struct instance {
    void *key;
    VkInstance handle;
    PFN_vkGetInstanceProcAddr gipa;
    PFN_vkDestroyInstance destroy;
    PFN_vkGetPhysicalDeviceSurfaceSupportKHR surface_support;
};

struct device {
    void *key;
    PFN_vkGetDeviceProcAddr gdpa;
    PFN_vkDestroyDevice destroy;
    PFN_vkCreateSwapchainKHR create_swapchain;
};

#define SLOTS 32
static pthread_mutex_t tables = PTHREAD_MUTEX_INITIALIZER;
static struct instance instances[SLOTS];
static struct device devices[SLOTS];

static void *dispatch_key(const void *handle) {
    return *(void *const *)handle;
}

/* The entry for `handle`, copied out; all zeroes when there is none. */
static struct instance instance_of(const void *handle) {
    void *key = dispatch_key(handle);
    struct instance found = {0};
    pthread_mutex_lock(&tables);
    for (int i = 0; i < SLOTS; i++) {
        if (instances[i].key == key) {
            found = instances[i];
            break;
        }
    }
    pthread_mutex_unlock(&tables);
    return found;
}

static struct device device_of(const void *handle) {
    void *key = dispatch_key(handle);
    struct device found = {0};
    pthread_mutex_lock(&tables);
    for (int i = 0; i < SLOTS; i++) {
        if (devices[i].key == key) {
            found = devices[i];
            break;
        }
    }
    pthread_mutex_unlock(&tables);
    return found;
}

static int keep_instance(const struct instance *entry) {
    int kept = 0;
    pthread_mutex_lock(&tables);
    for (int i = 0; i < SLOTS && !kept; i++) {
        if (!instances[i].key) {
            instances[i] = *entry;
            kept = 1;
        }
    }
    pthread_mutex_unlock(&tables);
    return kept;
}

static int keep_device(const struct device *entry) {
    int kept = 0;
    pthread_mutex_lock(&tables);
    for (int i = 0; i < SLOTS && !kept; i++) {
        if (!devices[i].key) {
            devices[i] = *entry;
            kept = 1;
        }
    }
    pthread_mutex_unlock(&tables);
    return kept;
}

static VKAPI_ATTR VkResult VKAPI_CALL create_instance(const VkInstanceCreateInfo *info, const VkAllocationCallbacks *allocator, VkInstance *out) {
    VkLayerInstanceCreateInfo *link = (VkLayerInstanceCreateInfo *)info->pNext;
    while (link && !(link->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO && link->function == VK_LAYER_LINK_INFO)) {
        link = (VkLayerInstanceCreateInfo *)link->pNext;
    }
    if (!link) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    PFN_vkGetInstanceProcAddr gipa = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    PFN_vkCreateInstance create = (PFN_vkCreateInstance)gipa(VK_NULL_HANDLE, "vkCreateInstance");
    if (!create) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    VkResult result = create(info, allocator, out);
    if (result != VK_SUCCESS) {
        return result;
    }
    struct instance entry = {
        .key = dispatch_key(*out),
        .handle = *out,
        .gipa = gipa,
        .destroy = (PFN_vkDestroyInstance)gipa(*out, "vkDestroyInstance"),
        .surface_support = (PFN_vkGetPhysicalDeviceSurfaceSupportKHR)gipa(*out, "vkGetPhysicalDeviceSurfaceSupportKHR"),
    };
    if (!keep_instance(&entry)) {
        entry.destroy(*out, allocator);
        return VK_ERROR_TOO_MANY_OBJECTS;
    }
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL destroy_instance(VkInstance handle, const VkAllocationCallbacks *allocator) {
    if (!handle) {
        return;
    }
    void *key = dispatch_key(handle);
    struct instance entry = instance_of(handle);
    pthread_mutex_lock(&tables);
    for (int i = 0; i < SLOTS; i++) {
        if (instances[i].key == key) {
            memset(&instances[i], 0, sizeof instances[i]);
        }
    }
    pthread_mutex_unlock(&tables);
    if (entry.destroy) {
        entry.destroy(handle, allocator);
    }
}

static VKAPI_ATTR VkResult VKAPI_CALL surface_support(VkPhysicalDevice physical, uint32_t family, VkSurfaceKHR surface, VkBool32 *supported) {
    struct instance entry = instance_of(physical);
    pthread_mutex_lock(&driver);
    VkResult result = entry.surface_support(physical, family, surface, supported);
    pthread_mutex_unlock(&driver);
    return result;
}

static VKAPI_ATTR VkResult VKAPI_CALL create_device(VkPhysicalDevice physical, const VkDeviceCreateInfo *info, const VkAllocationCallbacks *allocator, VkDevice *out) {
    VkLayerDeviceCreateInfo *link = (VkLayerDeviceCreateInfo *)info->pNext;
    while (link && !(link->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO && link->function == VK_LAYER_LINK_INFO)) {
        link = (VkLayerDeviceCreateInfo *)link->pNext;
    }
    if (!link) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    PFN_vkGetInstanceProcAddr gipa = link->u.pLayerInfo->pfnNextGetInstanceProcAddr;
    PFN_vkGetDeviceProcAddr gdpa = link->u.pLayerInfo->pfnNextGetDeviceProcAddr;
    link->u.pLayerInfo = link->u.pLayerInfo->pNext;
    PFN_vkCreateDevice create = (PFN_vkCreateDevice)gipa(instance_of(physical).handle, "vkCreateDevice");
    if (!create) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    long ms = env_ms("SLOW_VULKAN_MS");
    const char *released = NULL;
    if (ms > 0) {
        fprintf(stderr, "slow-driver: vkCreateDevice is held for at least %ld ms\n", ms);
        released = hold(ms, VULKAN_CAP_MS);
    }
    VkResult result = create(physical, info, allocator, out);
    if (released) {
        fputs(released, stderr);
    }
    if (result != VK_SUCCESS) {
        return result;
    }
    struct device entry = {
        .key = dispatch_key(*out),
        .gdpa = gdpa,
        .destroy = (PFN_vkDestroyDevice)gdpa(*out, "vkDestroyDevice"),
        .create_swapchain = (PFN_vkCreateSwapchainKHR)gdpa(*out, "vkCreateSwapchainKHR"),
    };
    if (!keep_device(&entry)) {
        entry.destroy(*out, allocator);
        return VK_ERROR_TOO_MANY_OBJECTS;
    }
    return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL destroy_device(VkDevice handle, const VkAllocationCallbacks *allocator) {
    if (!handle) {
        return;
    }
    void *key = dispatch_key(handle);
    struct device entry = device_of(handle);
    pthread_mutex_lock(&tables);
    for (int i = 0; i < SLOTS; i++) {
        if (devices[i].key == key) {
            memset(&devices[i], 0, sizeof devices[i]);
        }
    }
    pthread_mutex_unlock(&tables);
    if (entry.destroy) {
        entry.destroy(handle, allocator);
    }
}

static VKAPI_ATTR VkResult VKAPI_CALL create_swapchain(VkDevice handle, const VkSwapchainCreateInfoKHR *info, const VkAllocationCallbacks *allocator, VkSwapchainKHR *out) {
    struct device entry = device_of(handle);
    pthread_mutex_lock(&driver);
    VkResult result = entry.create_swapchain(handle, info, allocator, out);
    pthread_mutex_unlock(&driver);
    if (result == VK_SUCCESS) {
        fprintf(stderr, "slow-driver: swapchain made\n");
    }
    return result;
}

#define IS(what) (strcmp(name, what) == 0)

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL device_proc_addr(VkDevice handle, const char *name) {
    struct device entry = device_of(handle);
    if (!entry.gdpa) {
        return NULL;
    }
    PFN_vkVoidFunction next = entry.gdpa(handle, name);
    if (IS("vkGetDeviceProcAddr")) {
        return (PFN_vkVoidFunction)device_proc_addr;
    }
    if (IS("vkDestroyDevice")) {
        return (PFN_vkVoidFunction)destroy_device;
    }
    /* Only where the driver has it: a disabled extension's function stays NULL. */
    if (next && IS("vkCreateSwapchainKHR")) {
        return (PFN_vkVoidFunction)create_swapchain;
    }
    return next;
}

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL instance_proc_addr(VkInstance handle, const char *name) {
    if (IS("vkGetInstanceProcAddr")) {
        return (PFN_vkVoidFunction)instance_proc_addr;
    }
    if (IS("vkCreateInstance")) {
        return (PFN_vkVoidFunction)create_instance;
    }
    if (IS("vkCreateDevice")) {
        return (PFN_vkVoidFunction)create_device;
    }
    if (!handle) {
        return NULL;
    }
    struct instance entry = instance_of(handle);
    if (!entry.gipa) {
        return NULL;
    }
    PFN_vkVoidFunction next = entry.gipa(handle, name);
    if (IS("vkDestroyInstance")) {
        return (PFN_vkVoidFunction)destroy_instance;
    }
    if (IS("vkGetDeviceProcAddr")) {
        return (PFN_vkVoidFunction)device_proc_addr;
    }
    if (IS("vkDestroyDevice")) {
        return (PFN_vkVoidFunction)destroy_device;
    }
    if (next && IS("vkGetPhysicalDeviceSurfaceSupportKHR")) {
        return (PFN_vkVoidFunction)surface_support;
    }
    if (next && IS("vkCreateSwapchainKHR")) {
        return (PFN_vkVoidFunction)create_swapchain;
    }
    return next;
}

EXPORT VKAPI_ATTR VkResult VKAPI_CALL vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface *negotiate) {
    if (negotiate->sType != LAYER_NEGOTIATE_INTERFACE_STRUCT || negotiate->loaderLayerInterfaceVersion < 2) {
        return VK_ERROR_INITIALIZATION_FAILED;
    }
    negotiate->loaderLayerInterfaceVersion = 2;
    negotiate->pfnGetInstanceProcAddr = instance_proc_addr;
    negotiate->pfnGetDeviceProcAddr = device_proc_addr;
    negotiate->pfnGetPhysicalDeviceProcAddr = NULL;
    return VK_SUCCESS;
}
