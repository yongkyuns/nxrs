/* Qualification only: count every native heap request, including failed and
 * transient allocations. Flat builds can have distinct user and kernel heaps.
 */
#include <nuttx/config.h>
#include <nuttx/mm/mm.h>
#include <stdint.h>
#include <stdbool.h>

bool syslog_probe_heap_requests(uint64_t counts[2])
{
#ifdef CONFIG_MM_ALLOC_REQUEST_TRACE
  counts[0] = mm_alloc_requests(USR_HEAP);
  counts[1] = KRN_HEAP != USR_HEAP ? mm_alloc_requests(KRN_HEAP) : 0;
  return true;
#else
  (void)counts;
  return false;
#endif
}

/* Positive control for the native kernel heap, separate from Rust's allocator. */
bool syslog_probe_kernel_control(void)
{
#ifdef CONFIG_MM_ALLOC_REQUEST_TRACE
  uint64_t before = mm_alloc_requests(KRN_HEAP);
  FAR void *allocation = mm_malloc(KRN_HEAP, 47);
  if (allocation == NULL)
    {
      return false;
    }

  mm_free(KRN_HEAP, allocation);
  return mm_alloc_requests(KRN_HEAP) > before;
#else
  return false;
#endif
}
