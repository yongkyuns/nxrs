/* Exercise the pinned NuttX Wi-Fi allocator callbacks with simulated radio
 * events. The NuttX target uses the real allocator and fixed-pool locks.
 */
#undef NDEBUG
#include <assert.h>
#include <stdbool.h>
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#ifdef __NuttX__
#  include <nuttx/config.h>
#  include <sys/param.h>
#  include <nuttx/mm/mm.h>
#  include <nuttx/kmalloc.h>
#  include <nuttx/mm/fixed_pool.h>
#  include <nuttx/atomic.h>
#  ifndef CONFIG_MM_ALLOC_REQUEST_TRACE
#    error Native heap request tracing is required
#  endif
static uint64_t heap_count(void) { return mm_alloc_requests(KRN_HEAP); }
static bool esp32s3_ptr_extram(void *ptr) { (void)ptr; return false; }
#else
#  include "include/nuttx/mm/fixed_pool.h"
#  define CONFIG_MM_KERNEL_HEAP 1
#  define MIN(a, b) ((a) < (b) ? (a) : (b))
typedef int atomic_t;
#define atomic_read(p) (*(p))
#define atomic_read_acquire(p) (*(p))
#define atomic_add_relaxed(p, n) (*(p) += (n))
#define atomic_or_release(p, n) (*(p) |= (n))
#define atomic_and_release(p, n) (*(p) &= (n))
#endif

#define CONFIG_ESP32S3_RADIO_BUFFER_POOLS 1
#ifndef CONFIG_ESPRESSIF_WIFI_DYNAMIC_RX_BUFFER_NUM
#  define CONFIG_ESPRESSIF_WIFI_DYNAMIC_RX_BUFFER_NUM 32
#endif

static const char wifi_event[] = "wifi";
#define WIFI_EVENT wifi_event
enum { WIFI_EVENT_STA_START, WIFI_EVENT_STA_STOP, WIFI_EVENT_AP_START,
       WIFI_EVENT_AP_STOP };
static int esp_event_post(const char *base, int id, void *data, size_t size,
                          uint32_t ticks)
{
    (void)base; (void)id; (void)data; (void)size; (void)ticks;
    return 0;
}

#ifndef __NuttX__
static unsigned int heap_requests;
static uint64_t heap_count(void) { return heap_requests; }
static bool kmm_heapmember(void *ptr) { return ptr != NULL; }
static void *kmm_malloc(size_t size) { heap_requests++; return malloc(size); }
static void *kmm_calloc(size_t n, size_t size) { heap_requests++; return calloc(n, size); }
static void *kmm_realloc(void *ptr, size_t size) { heap_requests++; return realloc(ptr, size); }
static void *kmm_zalloc(size_t size) { return kmm_calloc(1, size); }
#define kmm_free free

/* Match the native ABI even on hosts without the libc extension. */
static void wipe(void *ptr, size_t size) { memset(ptr, 0, size); }
#define explicit_bzero wipe
#endif
#include "callbacks.h"

static void *internal_calloc(size_t size) { return esp_calloc_internal(1, size); }
static void *wifi_calloc(size_t size) { return esp_wifi_calloc(1, size); }
static void *internal_realloc(size_t size) { return esp_realloc_internal(NULL, size); }
static void *wifi_realloc(size_t size) { return esp_wifi_realloc(NULL, size); }

int radio_pool_test(void)
{
    uint64_t startup = heap_count();
    void *initial[10];
    for (unsigned int i = 0; i < 10; i++) {
        initial[i] = esp_malloc_internal(1712);
        assert(initial[i] && wifi_pool_size(initial[i]) == 0);
    }
    void *startup_small = esp_wifi_malloc(32);
    assert(startup_small && wifi_pool_size(startup_small) == 32);
    assert(heap_count() >= startup + 10);
    const uint64_t before = heap_count();
    assert(esp_event_post_wrapper(WIFI_EVENT, WIFI_EVENT_STA_START, NULL, 0, 0) == 0);
    startup_small = esp_wifi_realloc(startup_small, 128);
    assert(startup_small && wifi_pool_size(startup_small) == 128);
    esp_free(startup_small);
    void *(*allocators[])(size_t) = {
        esp_malloc, esp_malloc_internal, esp_wifi_malloc, internal_calloc,
        wifi_calloc, esp_wifi_zalloc, internal_realloc, wifi_realloc
    };
    for (unsigned int a = 0; a < sizeof(allocators) / sizeof(allocators[0]); a++) {
        /* Cover every size through the native frame range, not just the
         * expected allocation sizes from one measured workload. */
        for (size_t size = 0; size <= 2048; size++) {
            bool reserved = (size >= 1 && size <= 512) ||
                            (size >= 1537 && size <= 1712);
            void *ptr = allocators[a](size);
            assert((ptr != NULL) == reserved);
            if (ptr) {
                assert(wifi_pool_size(ptr) == size);
                if (a >= 3 && a <= 5) {
                    for (size_t i = 0; i < size; i++) assert(((uint8_t *)ptr)[i] == 0);
                }
                esp_free(ptr);
            }
        }
    }
    assert(esp_calloc_internal(SIZE_MAX, 2) == NULL);
    assert(esp_wifi_calloc(SIZE_MAX, 2) == NULL);
    const size_t sizes[] = {32, 128, 512, 1712};
    const unsigned int capacity[] = {9, 9, 10, CONFIG_ESPRESSIF_WIFI_DYNAMIC_RX_BUFFER_NUM};
    for (unsigned int c = 0; c < 4; c++) {
        void *slots[32];
        for (unsigned int i = 0; i < capacity[c]; i++) {
            slots[i] = esp_wifi_malloc(sizes[c]);
            assert(slots[i]);
        }
        assert(esp_malloc_internal(sizes[c]) == NULL);
        esp_free(slots[0]);
        assert(esp_wifi_malloc(sizes[c]) == slots[0]);
        for (unsigned int i = 0; i < capacity[c]; i++) esp_free(slots[i]);
    }
    void *ptr = esp_wifi_malloc(32);
    assert(ptr);
    memset(ptr, 0xa5, 32);
    assert(esp_wifi_realloc(ptr, 563) == NULL);
    assert(wifi_pool_size(ptr) == 32 && ((uint8_t *)ptr)[31] == 0xa5);
    ptr = esp_realloc_internal(ptr, 128);
    assert(ptr && wifi_pool_size(ptr) == 128 && ((uint8_t *)ptr)[31] == 0xa5);
    assert(esp_wifi_realloc(ptr, 0) == NULL);
    /* Native startup storage remains releasable after station start. */
    for (unsigned int i = 0; i < 10; i++) esp_free(initial[i]);
    assert(heap_count() == before);
    assert(esp32s3_wifi_pool_rejects_unreserved());
    assert(esp_event_post_wrapper(WIFI_EVENT, WIFI_EVENT_AP_START, NULL, 0, 0) == 0);
    assert(esp_event_post_wrapper(WIFI_EVENT, WIFI_EVENT_STA_STOP, NULL, 0, 0) == 0);
    assert(esp_malloc_internal(563) == NULL);
    assert(heap_count() == before);
    assert(esp_event_post_wrapper(WIFI_EVENT, WIFI_EVENT_AP_STOP, NULL, 0, 0) == 0);
    ptr = esp_malloc_internal(1712);
    assert(ptr && wifi_pool_size(ptr) == 0);
    esp_free(ptr);
    assert(heap_count() > before);
    return 0;
}

#ifndef __NuttX__
int main(void) { return radio_pool_test(); }
#endif
