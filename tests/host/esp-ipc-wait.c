/* Execute the pinned worker and sender against deterministic NuttX wait
 * boundaries. A blocked worker returns to the fixture's scheduler; only
 * the vendor callback code decides when to dispatch and acknowledge.
 */
#include <errno.h>
#include <stdbool.h>
#include <stdint.h>
#include <setjmp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define FAR
#define CONFIG_SMP_NCPUS 2
#define OK 0
#define ESP_OK 0
#define ESP_FAIL -1
#define ESP_ERR_INVALID_ARG -2
#define ESP_ERR_INVALID_STATE -3
#define OSINIT_OS_READY() true
#define TASK_CANCEL_DISABLE 1
#define TASK_CANCEL_ENABLE 0
#define CHECK(x) do { if (!(x)) { fprintf(stderr, "check failed: %s at %d\n", #x, __LINE__); exit(1); } } while (0)
#define DEBUGASSERT CHECK
#define PANIC() abort()

typedef int esp_err_t;
typedef void (*esp_ipc_func_t)(void *);
typedef enum { IPC_WAIT_NO, IPC_WAIT_FOR_START, IPC_WAIT_FOR_END } esp_ipc_wait_t;
typedef struct { unsigned count; } sem_t;
typedef struct { bool held; } mutex_t;
struct tcb_s { unsigned affinity; };

static struct tcb_s caller = {1}, worker = {2};
static struct tcb_s *current = &caller;
static struct tcb_s *s_ipc_task_handle[] = {&caller, &worker};
static mutex_t s_ipc_mutex[2];
static sem_t s_ipc_ack[2], s_ipc_notify[2];
static esp_ipc_func_t s_func[2], s_no_block_func[2];
static void *s_func_arg[2], *s_no_block_func_arg[2];
static esp_ipc_wait_t s_wait_for[2];
static bool s_no_block_func_and_arg_are_ready[2];
static bool interrupt_mutex, interrupt_ack, interrupt_notify, fail_mutex;
static unsigned callbacks;
static bool check_sender;
static bool check_cancellation;
static esp_ipc_wait_t expected_wait;
static jmp_buf worker_blocked;
static int cancel_state = TASK_CANCEL_ENABLE;

static int this_cpu(void) { return current == &worker; }
static struct tcb_s *this_task(void) { return current; }
static void esp_ipc_ensure_init(void) {}
static int ipc_task(int, char **);

static void dispatch_worker(void)
{
  CHECK(current == &caller);
  current = &worker;
  if (!setjmp(worker_blocked)) ipc_task(0, NULL);
  current = &caller;
}

static int nxmutex_lock(mutex_t *mutex)
{
  if (interrupt_mutex) {
    interrupt_mutex = false;
    return -EINTR;
  }
  if (fail_mutex) return -EINVAL;
  CHECK(!mutex->held);
  mutex->held = true;
  return 0;
}

static int nxmutex_unlock(mutex_t *mutex)
{
  CHECK(mutex->held && !s_func[1] && !s_ipc_ack[1].count);
  mutex->held = false;
  return 0;
}

static int nxsem_post(sem_t *sem)
{
  if (sem == &s_ipc_notify[1] && check_sender) {
    CHECK(s_ipc_mutex[1].held);
    if (check_cancellation) CHECK(cancel_state == TASK_CANCEL_DISABLE);
  }
  ++sem->count;
  return 0;
}

static int nxsem_wait(sem_t *sem)
{
  if (sem == &s_ipc_notify[1]) {
    CHECK(current == &worker);
    if (interrupt_notify) {
      interrupt_notify = false;
      return -EINTR;
    }
    if (!sem->count) longjmp(worker_blocked, 1);
  } else {
    CHECK(sem == &s_ipc_ack[1] && current == &caller);
    if (interrupt_ack) {
      interrupt_ack = false;
      return -EINTR;
    }
    if (!sem->count) dispatch_worker();
  }
  CHECK(sem->count);
  --sem->count;
  return 0;
}

/* This is the pinned NuttX helper's retry contract. */
static int nxsem_wait_uninterruptible(sem_t *sem)
{
  int ret;
  do { ret = nxsem_wait(sem); } while (ret == -EINTR);
  return ret;
}

static int task_setcancelstate(int state, int *old)
{
  if (old) *old = cancel_state;
  cancel_state = state;
  return 0;
}

/* FUNCTIONS */

static void callback(void *arg)
{
  CHECK(current == &worker && arg && !s_func[1]);
  if (check_sender) {
    CHECK(s_ipc_mutex[1].held);
    if (check_cancellation) CHECK(cancel_state == TASK_CANCEL_DISABLE);
  }
  CHECK(s_ipc_ack[1].count == (expected_wait == IPC_WAIT_FOR_START));
  ++*(unsigned *)arg;
  ++callbacks;
}

static void async_callback(void *arg)
{
  CHECK(current == &worker && arg);
  ++*(unsigned *)arg;
}

static void request(esp_ipc_wait_t wait)
{
  unsigned completed = 0;
  int original_cancel_state = cancel_state;
  expected_wait = wait;
  check_sender = true;
  CHECK(esp_ipc_call_and_wait(1, callback, &completed, wait) == ESP_OK);
  CHECK(completed == 1 && !s_ipc_mutex[1].held && !s_ipc_ack[1].count);
  CHECK(cancel_state == original_cancel_state);
}

int main(int argc, char **argv)
{
  CHECK(argc == 2);
  if (!strcmp(argv[1], "notify")) {
    unsigned completed = 0;
    unsigned async_completed = 0;
    expected_wait = IPC_WAIT_FOR_END;
    s_func_arg[1] = &completed;
    s_wait_for[1] = expected_wait;
    s_func[1] = callback;
    s_no_block_func[1] = async_callback;
    s_no_block_func_arg[1] = &async_completed;
    s_no_block_func_and_arg_are_ready[1] = true;
    /* Sender published but has not posted notification. An interrupted
     * worker wait must neither dispatch nor publish an acknowledgement. */
    interrupt_notify = true;
    dispatch_worker();
    CHECK(!completed && !async_completed && !s_ipc_ack[1].count);
    CHECK(s_func[1] == callback && s_no_block_func[1] == async_callback);
    nxsem_post(&s_ipc_notify[1]);
    nxsem_post(&s_ipc_notify[1]);
    dispatch_worker();
    CHECK(completed == 1 && async_completed == 1 && s_ipc_ack[1].count == 1);
    CHECK(!s_func[1] && !s_no_block_func[1] && !s_ipc_notify[1].count);
  } else if (!strcmp(argv[1], "mutex-error")) {
    unsigned completed = 0;
    fail_mutex = true;
    check_sender = true;
    CHECK(esp_ipc_call_and_wait(1, callback, &completed, IPC_WAIT_FOR_END) == ESP_FAIL);
    CHECK(!completed && !s_func[1] && !s_ipc_mutex[1].held);
    CHECK(!s_ipc_notify[1].count && !s_ipc_ack[1].count);
    CHECK(cancel_state == TASK_CANCEL_ENABLE);
  } else {
    interrupt_mutex = !strcmp(argv[1], "mutex");
    interrupt_ack = !strcmp(argv[1], "ack");
    check_cancellation = !strcmp(argv[1], "cancel");
    request(IPC_WAIT_FOR_END);
    cancel_state = TASK_CANCEL_DISABLE;
    request(IPC_WAIT_FOR_START);
    CHECK(callbacks == 2);
  }
  return 0;
}
