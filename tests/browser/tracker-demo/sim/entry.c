/* Exercise actual NuttX scheduler, POSIX pthread, semaphores and timers. */
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <time.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <errno.h>
#include <sys/types.h>
#include <poll.h>
#include <stddef.h>

/* The existing NuttX libc patches reserve bounded opaque POSIX storage. */
_Static_assert(sizeof(time_t) == 8 && sizeof(off_t) == 8, "time/file ABI");
_Static_assert(sizeof(pthread_attr_t) <= 5 * sizeof(uintptr_t), "pthread attr ABI");
_Static_assert(sizeof(pthread_mutex_t) <= 12 * sizeof(uintptr_t), "mutex ABI");
_Static_assert(sizeof(pthread_cond_t) <= 10 * sizeof(uintptr_t), "cond ABI");
_Static_assert(sizeof(pthread_condattr_t) <= 5 * sizeof(uintptr_t), "cond attr ABI");
_Static_assert(sizeof(pthread_rwlock_t) <= 24 * sizeof(uintptr_t), "rwlock ABI");
_Static_assert(sizeof(sem_t) <= 9 * sizeof(uintptr_t), "semaphore ABI");
_Static_assert(_Alignof(sem_t) <= _Alignof(uintptr_t), "semaphore alignment");
_Static_assert(_Alignof(pthread_mutex_t) <= _Alignof(uintptr_t), "mutex alignment");
_Static_assert(_Alignof(pthread_cond_t) <= _Alignof(uintptr_t), "cond alignment");
_Static_assert(_Alignof(pthread_attr_t) <= _Alignof(uintptr_t), "attr alignment");
_Static_assert(_Alignof(pthread_condattr_t) <= _Alignof(uintptr_t), "cond attr alignment");
_Static_assert(_Alignof(pthread_rwlock_t) <= _Alignof(uintptr_t), "rwlock alignment");
_Static_assert(sizeof(struct pollfd) == 24 && offsetof(struct pollfd, arg) == 12 &&
               offsetof(struct pollfd, cb) == 16 && offsetof(struct pollfd, priv) == 20,
               "poll descriptor ABI");
_Static_assert(sizeof(wchar_t) == 4 && (wchar_t)-1 < 0, "wchar ABI");
#include "sim_internal.h"
#include "h4_uart.h"

extern uint8_t tracker_panel_rgb565[];
extern volatile uint32_t tracker_frame_sequence, tracker_touch_input, tracker_touch_reads, tracker_model_error;
extern int tracker_sim_devices(void);
extern void host_tracker_register(uintptr_t panel, uintptr_t sequence, uintptr_t touch,
                                  uintptr_t reads, uintptr_t error, uintptr_t hci, unsigned size);
static struct uart_rambuf_s hci_buffers[2];


extern void host_trace(const char *);
extern int rust_probe(void);
static sem_t ready;
static sem_t ack;
static unsigned samples;
static int error;

static void *worker(void *arg)
{
  struct timespec duration = {0, 10000000};
  for (unsigned i = 0; i < 1000; i++)
    {
      if (nanosleep(&duration, NULL) || sem_post(&ready) || sem_wait(&ack))
        {
          error = 1;
          break;
        }
    }
  return NULL;
}

static int restartable(int argc, char **argv)
{
  if (sem_post(&ready)) return 1;
  return sem_wait(&ack);
}

int wasm_probe_main(int argc, char **argv)
{
  pthread_t thread;
  struct timespec start, end;
  char report[128];
  host_trace("NuttX SIM booted");
  if (sem_init(&ready, 0, 0) || sem_init(&ack, 0, 0) ||
      clock_gettime(CLOCK_MONOTONIC, &start) ||
      pthread_create(&thread, NULL, worker, NULL))
    host_abort(2);
  while (samples < 1000 && !error)
    {
      if (sem_wait(&ready)) host_abort(3);
      samples++;
      if (sem_post(&ack)) host_abort(4);
    }
  if (pthread_join(thread, NULL) || error || clock_gettime(CLOCK_MONOTONIC, &end))
    host_abort(5);
  int64_t elapsed = (int64_t)(end.tv_sec - start.tv_sec)*1000000000ll + end.tv_nsec-start.tv_nsec;
  snprintf(report, sizeof(report), "NUTTX_WASM_PROBE samples=%u virtual_ms=%lld", samples, (long long)(elapsed/1000000));
  host_trace(report);
  if (samples != 1000 || elapsed < 10000000000ll) host_abort(6);
  int pid = task_create("restart-test", 100, 16384, restartable, NULL);
  if (pid < 0 || sem_wait(&ready) || task_restart(pid) ||
      sem_wait(&ready) || task_delete(pid)) host_abort(10);
  sem_destroy(&ready);
  sem_destroy(&ack);
  host_trace("NUTTX_WASM_PROBE task restart passed");
  int ret = tracker_sim_devices();
  if (ret < 0)
    {
      printf("device registration failed: %d\n", ret);
      host_abort(7);
    }
  ret = h4_ram_uart_register("/dev/tracker_hci", hci_buffers);
  if (ret < 0) host_abort(8);
  host_tracker_register((uintptr_t)tracker_panel_rgb565, (uintptr_t)&tracker_frame_sequence,
                        (uintptr_t)&tracker_touch_input, (uintptr_t)&tracker_touch_reads,
                        (uintptr_t)&tracker_model_error, (uintptr_t)hci_buffers, CONFIG_RAM_UART_BUFSIZE);
  ret = h4_uart_register("/dev/tracker_hci");
  if (ret < 0)
    {
      printf("Bluetooth registration failed: %d\n", ret);
      host_abort(9);
    }
  host_abort(rust_probe());
  return 0;
}
