#include <nuttx/kmalloc.h>

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void *execution_heap_allocate(bool kernel, size_t alignment, size_t size)
{
  if (alignment <= sizeof(uintptr_t))
    {
      return kernel ? kmm_malloc(size) : kumm_malloc(size);
    }

  return kernel ? kmm_memalign(alignment, size) :
                  kumm_memalign(alignment, size);
}

bool execution_heap_member(bool kernel, void *pointer)
{
  return kernel ? kmm_heapmember(pointer) : umm_heapmember(pointer);
}

void execution_heap_free(bool kernel, void *pointer)
{
  if (kernel)
    {
      kmm_free(pointer);
    }
  else
    {
      kumm_free(pointer);
    }
}
