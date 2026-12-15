#include <nuttx/config.h>
#include <nuttx/kmalloc.h>

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#if defined(CONFIG_BUILD_FLAT) && defined(CONFIG_MM_KERNEL_HEAP) && \
    defined(CONFIG_ARCH_CHIP_ESP32S3) && defined(CONFIG_ESP32S3_SPIRAM_USER_HEAP)
#  define EXECUTION_SPLIT_HEAP
uint32_t esp_spiram_allocable_vaddr_start(void);
uint32_t esp_spiram_allocable_vaddr_end(void);
#endif

uintptr_t execution_external_heap_start(void)
{
#ifdef EXECUTION_SPLIT_HEAP
  return esp_spiram_allocable_vaddr_start();
#else
  return 0;
#endif
}

uintptr_t execution_external_heap_end(void)
{
#ifdef EXECUTION_SPLIT_HEAP
  return esp_spiram_allocable_vaddr_end();
#else
  return 0;
#endif
}

void *execution_heap_allocate(bool internal, size_t alignment, size_t size)
{
#ifdef EXECUTION_SPLIT_HEAP
  if (alignment <= sizeof(uintptr_t))
    {
      return internal ? kmm_malloc(size) : kumm_malloc(size);
    }

  return internal ? kmm_memalign(alignment, size) :
                    kumm_memalign(alignment, size);
#else
  return NULL;
#endif
}

void execution_heap_free(bool internal, void *pointer)
{
#ifdef EXECUTION_SPLIT_HEAP
  if (internal)
    {
      kmm_free(pointer);
    }
  else
    {
      kumm_free(pointer);
    }
#endif
}
