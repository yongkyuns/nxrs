/* Exercise the actual NuttX queue operations with controlled IRQ lock state. */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stddef.h>
#include <errno.h>
#include <nuttx/list.h>

#define FAR
#define inline_function inline
#define DEBUGASSERT assert
#define OK 0
#define WDOG_MAX_DELAY 10000
#define clock_compare(a,b) ((a) <= (b))
#define work_available(work) ((work)->worker == NULL)
#define wq_get_worker(wq) ((struct kworker_s *)((char *)(wq) + sizeof(*(wq))))

typedef unsigned irqstate_t;
typedef unsigned clock_t;
typedef unsigned sem_t;
typedef int pid_t;
typedef uintptr_t wdparm_t;
typedef void (*worker_t)(void *);
struct work_s { struct list_node node; worker_t worker; void *arg; clock_t qtime; };
struct wdog_s { bool active; clock_t due; };
struct kworker_s { pid_t pid; struct work_s *work; sem_t wait; int16_t wait_count; };
struct kwork_wqueue_s {
  struct list_node expired, pending;
  sem_t sem;
  unsigned lock;
  uint8_t nthreads;
  struct wdog_s timer;
};
static unsigned global_depth, bad_order, waits, now;
static bool private_held;

static irqstate_t enter_critical_section(void) { return global_depth++; }
static void leave_critical_section(irqstate_t flags) { assert(global_depth == flags + 1); global_depth = flags; }
static irqstate_t spin_lock_irqsave(unsigned *lock)
{
  (void)lock;
  assert(!private_held);
  bad_order += global_depth != 0; /* global -> queue */
  private_held = true;
  return global_depth;
}
static void spin_unlock_irqrestore(unsigned *lock, irqstate_t flags)
{
  (void)lock;
  assert(private_held && flags == global_depth);
  private_held = false;
}
static unsigned clock_systime_ticks(void) { return now; }
static unsigned clock_delay2abstick(unsigned delay) { return now + delay; }
static int wd_start_abstick(struct wdog_s *wd, clock_t tick, void (*func)(wdparm_t), wdparm_t arg)
{
  (void)func; (void)arg;
  bad_order += private_held || global_depth == 0; /* queue -> global */
  wd->active = true; wd->due = tick;
  return OK;
}
static int wd_cancel(struct wdog_s *wd)
{
  bad_order += private_held || global_depth == 0;
  wd->active = false;
  return OK;
}
static int nxsem_post(sem_t *sem) { assert(!private_held); ++*sem; return OK; }
static int nxsem_wait_uninterruptible(sem_t *sem)
{ (void)sem; assert(!private_held && !global_depth); ++waits; return OK; }
static pid_t nxsched_gettid(void) { return 1; }
static void work_timer_expired(wdparm_t arg) { (void)arg; }
static void callback(void *arg) { (void)arg; }
#include "work_queue.inc"

int main(void)
{
  struct { struct kwork_wqueue_s queue; struct kworker_s worker; } fixture = {0};
  struct kwork_wqueue_s *queue = &fixture.queue;
  struct work_s first = {0}, second = {0}, immediate = {0};
  list_initialize(&queue->expired);
  list_initialize(&queue->pending);
  queue->nthreads = 1;
  now = 100;
  assert(work_queue_wq(queue, &first, callback, NULL, 20) == OK);
  assert(queue->timer.active && queue->timer.due == 120);
  assert(work_queue_wq(queue, &second, callback, NULL, 10) == OK);
  assert(queue->timer.due == 110);
  assert(work_qcancel(queue, false, &second) == OK);
  assert(queue->timer.active && queue->timer.due == 120);
  assert(work_queue_wq(queue, &first, callback, NULL, 30) == OK);
  assert(queue->timer.due == 130);
  assert(work_qcancel(queue, false, &first) == OK && !queue->timer.active);
  assert(work_queue_next_wq(queue, &first, callback, NULL, 5) == OK);
  assert(queue->timer.due == 135);
  /* The camera ISR can submit immediate work inside the global section. */
  irqstate_t flags = enter_critical_section();
  assert(work_queue_wq(queue, &immediate, callback, NULL, 0) == OK);
  assert(global_depth == 1 && queue->sem == 1);
  leave_critical_section(flags);
  assert(work_qcancel(queue, false, &immediate) == OK);
  assert(work_qcancel(queue, false, &first) == OK && !queue->timer.active);
  fixture.worker.pid = 2;
  fixture.worker.work = &first;
  assert(work_qcancel(queue, true, &first) == OK);
  assert(waits == 1 && fixture.worker.wait_count == 1);
  assert(!global_depth && !private_held);
  assert(bad_order == 0);
  return 0;
}
