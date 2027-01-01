/* Test-only native allocation attribution. The existing diagnostic allocator
 * invokes this hook before recorder filtering, including failed requests. */
#include <nuttx/config.h>
#include <nuttx/irq.h>
#include <nuttx/mm/mm.h>
#include <nuttx/sched.h>
#include <nuttx/sched_note.h>
#include <stdbool.h>
#include <string.h>
#include "heap_requests.h"

#ifndef CONFIG_MM_ALLOC_REQUEST_TRACE
#  error Allocation qualification requires diagnostic heap request tracing
#endif

static const char *const workers[] =
{
  "imu-acquire", "gnss-acquire", "fusion-service", "motion_tracker",
  "tracker-comms", "wifi", "cellular", "touch", "BT_HCI_Tx", "BT_Conn_Tx",
  "telemetry-store"
};
_Static_assert(sizeof(workers) / sizeof(workers[0]) ==
               TRACKER_OTHER_REQUESTS - TRACKER_IMU_REQUESTS,
               "request observation layout");

static uint64_t requests[TRACKER_REQUEST_FIELDS];
static bool measuring;
static pid_t control_pid = -1;
static uint64_t control_requests;
volatile uint64_t tracker_heap_requests[TRACKER_REQUEST_FIELDS];
volatile int32_t tracker_heap_requests_status;

void __real_sched_note_heap_request(void *heap, uint64_t id,
                                    uint8_t operation, size_t size,
                                    void *caller, void *oldmem,
                                    size_t alignment);

void __wrap_sched_note_heap_request(void *heap, uint64_t id,
                                    uint8_t operation, size_t size,
                                    void *caller, void *oldmem,
                                    size_t alignment)
{
  irqstate_t flags = enter_critical_section_notrace();
  struct tcb_s *task = measuring || control_pid >= 0 ? nxsched_self() : NULL;
  if (task != NULL && task->pid == control_pid)
    {
      control_requests++;
    }
  if (measuring)
    {
      unsigned int index = TRACKER_OTHER_REQUESTS;
      if (task != NULL)
        {
          for (unsigned int i = 0; i < sizeof(workers) / sizeof(workers[0]); i++)
            {
              if (strcmp(task->name, workers[i]) == 0)
                {
                  index = TRACKER_IMU_REQUESTS + i;
                  break;
                }
            }
        }
      requests[index]++;
    }
  leave_critical_section_notrace(flags);
  __real_sched_note_heap_request(heap, id, operation, size, caller,
                                 oldmem, alignment);
}

/* Exercise the allocator and hook with a transient native allocation from
 * each heap. A missing, inactive or filtered trace cannot pass this control. */
static bool positive_control(struct mm_heap_s *heap)
{
  uint64_t before = mm_alloc_requests(heap);
  irqstate_t flags = enter_critical_section_notrace();
  control_pid = nxsched_self()->pid;
  control_requests = 0;
  leave_critical_section_notrace(flags);

  void *allocation = mm_malloc(heap, 47);
  bool allocated = allocation != NULL;
  if (allocated)
    {
      mm_free(heap, allocation);
    }

  flags = enter_critical_section_notrace();
  control_pid = -1;
  bool seen = control_requests != 0;
  leave_critical_section_notrace(flags);
  return allocated && seen && mm_alloc_requests(heap) > before;
}

int tracker_heap_request_snapshot(void)
{
  if (!measuring)
    {
      bool valid = positive_control(KRN_HEAP);
#ifdef CONFIG_MM_KERNEL_HEAP
      valid = positive_control(USR_HEAP) && valid;
#endif
      if (!valid)
        {
          tracker_heap_requests_status = -1;
          return -1;
        }
    }

  irqstate_t flags = enter_critical_section_notrace();
  measuring = true;
  requests[TRACKER_KERNEL_REQUESTS] = mm_alloc_requests(KRN_HEAP);
#ifdef CONFIG_MM_KERNEL_HEAP
  requests[TRACKER_USER_REQUESTS] = mm_alloc_requests(USR_HEAP);
#endif
  for (unsigned int i = 0; i < TRACKER_REQUEST_FIELDS; i++)
    {
      tracker_heap_requests[i] = requests[i];
    }
  tracker_heap_requests_status = 1;
  leave_critical_section_notrace(flags);
  return 0;
}
