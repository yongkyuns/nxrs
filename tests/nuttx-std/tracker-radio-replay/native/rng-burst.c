/* SPDX-License-Identifier: MIT */
/* Test-only raw SDK RNG calls with RF active, before normal advertising. */
#include <nuttx/arch.h>
#include <nuttx/irq.h>
#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <pthread.h>
#include <sched.h>
#include <semaphore.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdint.h>
#include <time.h>
#include <unistd.h>

#define DENSE_PAIRS 128
#define ALTERNATING 512
#define BURST_WORDS 2048
#define WAIT_CYCLES (1778U * 3U) /* CoreS3: CPU 240 MHz, APB 80 MHz. */

extern uint32_t esp_random(void);
extern uint32_t esp_clk_cpu_freq(void);
extern uint32_t esp_clk_apb_freq(void);
extern uint64_t esp_timer_get_time(void);
struct bt_eir_s;
int __real_bt_start_advertising(uint8_t type, const struct bt_eir_s *ad,
                               const struct bt_eir_s *sd);

struct result
{
  unsigned core;
  uint32_t dense_min;
  uint32_t alternate_min;
  unsigned full_waits;
  unsigned alternated;
  unsigned burst_words;
  uint64_t start_us;
  uint64_t end_us;
  bool pass;
};

static sem_t start;
static sem_t turn[2];
static sem_t ready[2];
static uint64_t previous_us;
static bool cancelled;

static uint32_t cycles(void)
{
  uint32_t value;
  __asm__ volatile("rsr.ccount %0" : "=a"(value) :: "memory");
  return value;
}

static bool wait_sem(sem_t *sem)
{
  struct timespec deadline;
  if (clock_gettime(CLOCK_REALTIME, &deadline) < 0)
    return false;
  deadline.tv_sec += 10;
  int ret;
  do
    ret = sem_timedwait(sem, &deadline);
  while (ret < 0 && errno == EINTR);
  return ret == 0;
}

static void *sample(void *arg)
{
  struct result *r = arg;
  unsigned core = r->core;
  unsigned other = core ^ 1;
  if (!wait_sem(&start) || cancelled || sched_getcpu() != (int)core ||
      !wait_sem(&turn[core]))
    return NULL;

  r->dense_min = UINT32_MAX;
  for (unsigned i = 0; i < DENSE_PAIRS; i++)
    {
      /* Mask only this pair to exclude observation gaps due to preemption.
       * The SDK itself still owns the shared RNG lock and entropy delay.
       */
      irqstate_t flags = up_irq_save();
      (void)esp_random();
      uint32_t before = cycles();
      (void)esp_random();
      uint32_t elapsed = cycles() - before;
      up_irq_restore(flags);
      if (elapsed < r->dense_min)
        r->dense_min = elapsed;
    }
  sem_post(&turn[other]);
  sem_post(&ready[core]);
  if (!wait_sem(&ready[other]))
    return NULL;

  r->alternate_min = UINT32_MAX;
  bool interval_ok = true;
  for (unsigned i = 0; i < ALTERNATING; i++)
    {
      if (!wait_sem(&turn[core]))
        return NULL;
      irqstate_t flags = up_irq_save();
      uint32_t before = cycles();
      (void)esp_random();
      uint32_t elapsed = cycles() - before;
      uint64_t now = esp_timer_get_time();
      up_irq_restore(flags);
      /* Independent shared microsecond timer. Allow two microseconds for
       * observation/quantization; other RF calls may legitimately interpose.
       */
      if (previous_us && (now < previous_us || now - previous_us < 20))
        interval_ok = false;
      previous_us = now;
      r->alternated++;
      if (elapsed < r->alternate_min)
        r->alternate_min = elapsed;
      if (elapsed >= WAIT_CYCLES)
        r->full_waits++;
      sem_post(&turn[other]);
    }
  sem_post(&ready[core]);
  if (!wait_sem(&ready[other]))
    return NULL;

  r->start_us = esp_timer_get_time();
  for (unsigned i = 0; i < BURST_WORDS; i++)
    {
      (void)esp_random();
      r->burst_words++;
    }
  r->end_us = esp_timer_get_time();
  r->pass = interval_ok && sched_getcpu() == (int)core &&
            r->dense_min >= WAIT_CYCLES - 128 && r->full_waits > 0;
  return NULL;
}

static int qualify(void)
{
  struct result result[2] = {{.core = 0}, {.core = 1}};
  pthread_t threads[2];
  unsigned started = 0;
  if (esp_clk_cpu_freq() != 240000000 || esp_clk_apb_freq() != 80000000)
    return -EINVAL;

  /* Require the normal guarded RF entropy endpoint to admit a read before
   * exercising the vendor sampler directly. No random values are retained.
   */
  int fd = open("/dev/random", O_RDONLY | O_NONBLOCK);
  if (fd < 0)
    return -errno;
  uint8_t sample_byte;
  ssize_t amount = -1;
  for (unsigned retry = 0; retry < 20 && amount != 1; retry++)
    {
      amount = read(fd, &sample_byte, 1);
      if (amount != 1)
        usleep(10000);
    }
  close(fd);
  if (amount != 1)
    return -EAGAIN;

  sem_t *gates[] = {&start, &turn[0], &turn[1], &ready[0], &ready[1]};
  unsigned gates_count = sizeof(gates) / sizeof(gates[0]);
  for (unsigned i = 0; i < gates_count; i++)
    {
      if (sem_init(gates[i], 0, gates[i] == &turn[0] ? 1 : 0) != 0)
        {
          while (i > 0)
            sem_destroy(gates[--i]);
          return -EIO;
        }
    }
  for (unsigned core = 0; core < 2; core++)
    {
      pthread_attr_t attr;
      cpu_set_t mask;
      CPU_ZERO(&mask);
      CPU_SET(core, &mask);
      if (pthread_attr_init(&attr) != 0)
        break;
      int ret = pthread_attr_setaffinity_np(&attr, sizeof(mask), &mask);
      if (ret == 0)
        ret = pthread_attr_setstacksize(&attr, 4096);
      if (ret == 0)
        ret = pthread_create(&threads[core], &attr, sample, &result[core]);
      pthread_attr_destroy(&attr);
      if (ret != 0)
        break;
      started++;
    }
  cancelled = started != 2;
  for (unsigned core = 0; core < started; core++)
    sem_post(&start);
  for (unsigned core = 0; core < started; core++)
    pthread_join(threads[core], NULL);
  sem_destroy(&start);
  for (unsigned core = 0; core < 2; core++)
    {
      sem_destroy(&turn[core]);
      sem_destroy(&ready[core]);
    }
  if (cancelled)
    return -EIO;

  uint64_t first = result[0].start_us < result[1].start_us ? result[0].start_us : result[1].start_us;
  uint64_t last = result[0].end_us > result[1].end_us ? result[0].end_us : result[1].end_us;
  uint64_t elapsed = last >= first ? last - first : 0;
  bool overlap = result[0].start_us < result[1].end_us && result[1].start_us < result[0].end_us;
  uint64_t minimum = ((2 * BURST_WORDS - 1) * 1778U + 79) / 80 - 2;
  bool pass = overlap && elapsed >= minimum;
  for (unsigned core = 0; core < 2; core++)
    {
      struct result *r = &result[core];
      printf("RNG_BURST core=%u dense_min_cycles=%" PRIu32 " alternating_min_cycles=%" PRIu32
             " cross_full=%u alternating=%u burst_words=%u pass=%d\n",
             core, r->dense_min, r->alternate_min, r->full_waits, r->alternated,
             r->burst_words, r->pass);
      pass = pass && r->pass && r->alternated == ALTERNATING && r->burst_words == BURST_WORDS;
    }
  printf("RNG_BURST elapsed_us=%" PRIu64 " minimum_us=%" PRIu64 " overlap=%d %s\n",
         elapsed, minimum, overlap, pass ? "PASS" : "FAIL");
  return pass ? 0 : -EIO;
}

int __wrap_bt_start_advertising(uint8_t type, const struct bt_eir_s *ad,
                               const struct bt_eir_s *sd)
{
  static bool tested;
  if (!tested)
    {
      tested = true;
      int result = qualify();
      if (result != 0)
        {
          printf("RNG_BURST FAIL status=%d\n", result);
          return result;
        }
    }
  return __real_bt_start_advertising(type, ad, sd);
}
