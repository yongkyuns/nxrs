/* SPDX-License-Identifier: MIT */
/* The MPS2 allocator uses the board's full SRAM bank, irrespective of
 * CONFIG_RAM_SIZE. Limit the test's flat heap to the Pico's SRAM extent. */
#include <nuttx/config.h>
#include <assert.h>
#include <stddef.h>
#include <stdint.h>

_Static_assert(CONFIG_MM_REGIONS == 1, "PIL requires one heap region");

void __real_up_allocate_heap(void **heap_start, size_t *heap_size);
void __wrap_up_allocate_heap(void **heap_start, size_t *heap_size)
{
  __real_up_allocate_heap(heap_start, heap_size);
  uintptr_t start = (uintptr_t)*heap_start;
  uintptr_t end = CONFIG_RAM_START + CONFIG_RAM_SIZE;
  DEBUGASSERT(start >= CONFIG_RAM_START && start < end);
  if (*heap_size > end - start)
    {
      *heap_size = end - start;
    }
}
