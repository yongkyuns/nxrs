/* Check the native delayed-free drain with independent CPU queues. */
#include <assert.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define FAR
#define CONFIG_BUILD_FLAT 1
#define CONFIG_SMP 1
#define CONFIG_SMP_NCPUS 2
#define CONFIG_MM_FREE_DELAYCOUNT_MAX 2

typedef int irqstate_t;
struct mm_delaynode_s { struct mm_delaynode_s *flink; };
struct mm_heap_s {
  struct mm_delaynode_s *mm_delaylist[CONFIG_SMP_NCPUS];
  unsigned mm_delaycount[CONFIG_SMP_NCPUS];
  bool locked;
};
static unsigned freed;
static int cpu;
static int this_cpu(void) { return cpu; }
static irqstate_t mm_lock_irq(struct mm_heap_s *heap)
{ assert(!heap->locked); heap->locked = true; return 0; }
static void mm_unlock_irq(struct mm_heap_s *heap, irqstate_t state)
{ assert(heap->locked && !state); heap->locked = false; }
static void mm_delayfree(struct mm_heap_s *heap, void *node, bool delay)
{ assert(!heap->locked && node && !delay); ++freed; }
/* FUNCTIONS */

int main(void)
{
  struct mm_delaynode_s first = {NULL}, second = {&first}, third = {NULL};
  struct mm_heap_s heap = { .mm_delaylist = {&second, &third}, .mm_delaycount = {2, 1} };
  assert(free_delaylist(&heap, false));
  assert(freed == 2 && !heap.mm_delaylist[0] && heap.mm_delaylist[1] == &third);
  assert(!heap.mm_delaycount[0] && heap.mm_delaycount[1] == 1);
  cpu = 1;
  assert(!free_delaylist(&heap, false)); /* Below the local batching threshold. */
  cpu = 0;
  assert(free_delaylist(&heap, true)); /* Allocation pressure drains the idle peer. */
  assert(freed == 3 && !heap.mm_delaylist[1] && !heap.mm_delaycount[1]);
  assert(!free_delaylist(&heap, true) && !heap.locked);
  return 0;
}
