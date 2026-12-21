/* SPDX-License-Identifier: MIT */
/* Fixture-only platform observations, not camera or streaming policy. */

#include <nuttx/config.h>
#include <nuttx/clock.h>
#include <nuttx/mm/mm.h>
#include <nuttx/sched.h>
#include <nuttx/arch.h>
#include <nuttx/spinlock.h>
#include <malloc.h>
#include <limits.h>
#include <stdint.h>
#include <time.h>
#include <string.h>
#include <netinet/in.h>
#include <netutils/netlib.h>
#include <unistd.h>
#include <sched.h>
#ifdef CONFIG_ARCH_CHIP_ESP32S3
#include "arch/xtensa/src/esp32s3/esp-hal-3rdparty/components/esp_hw_support/include/esp_private/esp_clk.h"
#endif

uint32_t nxrs_stream_cpu_frequency(void)
{
#ifdef CONFIG_ARCH_CHIP_ESP32S3
  return esp_clk_cpu_freq();
#else
  return 0;
#endif
}
/* Scalar-only fixture observation; target TCB layout never crosses into Rust. */
int nxrs_stream_worker_stack(uint32_t values[2])
{
#ifdef CONFIG_STACK_COLORATION
  struct tcb_s *tcb = nxsched_get_tcb(gettid());
  if (tcb == NULL) return -1;
  values[0] = tcb->adj_stack_size;
  values[1] = up_check_tcbstack(tcb, tcb->adj_stack_size);
  return 0;
#else
  return -1;
#endif
}

int nxrs_stream_address(uint8_t address[4])
{
  struct in_addr value;
  /* The physical Wi-Fi profiles and their provider use the station wlan0. */
  if (netlib_get_ipv4addr("wlan0", &value) < 0 || value.s_addr == INADDR_ANY)
    {
      return -1;
    }

  memcpy(address, &value.s_addr, 4);
  return 0;
}

static int stream_metrics(uint32_t values[2], uint64_t times[3],
                          uint64_t *cores, uint32_t *heap_detail)
{
  irqstate_t flags;
  clock_t idle_runtime[CONFIG_SMP_NCPUS];
  clock_t caller_runtime;
  uint64_t idle_us = 0;
  struct timespec wall;
  struct timespec idle_time;
  struct timespec cpu;
  if (perf_getfreq() == 0 || perf_getfreq() == ULONG_MAX)
    {
      return -1;
    }

  flags = enter_critical_section();
  clock_t current = perf_gettime();
  FAR struct tcb_s *caller = nxsched_get_tcb(gettid());
  if (caller == NULL) { leave_critical_section(flags); return -1; }
  caller_runtime = caller->run_time + current - caller->run_start;
  for (int cpu_index = 0; cpu_index < CONFIG_SMP_NCPUS; ++cpu_index)
    {
      FAR struct tcb_s *idle = nxsched_get_tcb(cpu_index);
      if (idle == NULL) { leave_critical_section(flags); return -1; }
      idle_runtime[cpu_index] = idle->run_time;
      if (idle->task_state == TSTATE_TASK_RUNNING)
        idle_runtime[cpu_index] += current - idle->run_start;
    }
  leave_critical_section(flags);
  if (clock_gettime(CLOCK_MONOTONIC, &wall) < 0)
    {
      return -1;
    }

  struct mallinfo user = mallinfo();
  struct mallinfo kernel = kmm_mallinfo();
  values[0] = user.uordblks;
  values[1] = kernel.uordblks;
  if (heap_detail != NULL)
    {
      heap_detail[0] = user.fordblks;
      heap_detail[1] = user.mxordblk;
      heap_detail[2] = kernel.fordblks;
      heap_detail[3] = kernel.mxordblk;
    }
  /* NuttX CLOCK_THREAD_CPUTIME_ID calls up_perf_convert directly, which does
   * not convert the shared tick fallback. Match perf_gettime with perf_convert. */
  perf_convert(caller_runtime, &cpu);
  /* Mean idle time per CPU, including a currently running remote idle slice.
   * The Rust fixture computes utilization against one wall-time interval.
   * Thread CPU below observes only the caller, not the numerical helper. */
  if (cores != NULL)
    {
      cores[0] = CONFIG_SMP_NCPUS;
      cores[1] = cores[2] = 0;
    }
  for (int cpu_index = 0; cpu_index < CONFIG_SMP_NCPUS; ++cpu_index)
    {
      perf_convert(idle_runtime[cpu_index], &idle_time);
      uint64_t core_idle = (uint64_t)idle_time.tv_sec * 1000000 + idle_time.tv_nsec / 1000;
      idle_us += core_idle;
      if (cores != NULL && cpu_index < 2) cores[cpu_index + 1] = core_idle;
    }
  times[0] = (uint64_t)wall.tv_sec * 1000000 + wall.tv_nsec / 1000;
  times[1] = idle_us / CONFIG_SMP_NCPUS;
  times[2] = (uint64_t)cpu.tv_sec * 1000000 + cpu.tv_nsec / 1000;
  return 0;
}

int nxrs_stream_metrics(uint32_t values[2], uint64_t times[3])
{
  return stream_metrics(values, times, NULL, NULL);
}

int nxrs_stream_metrics_cores(uint32_t values[6], uint64_t times[3], uint64_t cores[3])
{
  return stream_metrics(values, times, cores, values + 2);
}


#if defined(CONFIG_ARCH_CHIP_ESP32S3) && CONFIG_SMP_NCPUS == 2
#include "arch/xtensa/src/common/xtensa.h"
#include <arch/xtensa/xtensa_coproc.h>
#include <pthread.h>
#include <semaphore.h>

static int fixture_vector_enabled(void)
{
  return (xtensa_get_cpenable() & (1 << 3)) != 0;
}

static int fixture_vector_enter(uint32_t *state)
{
  state[0] = fixture_vector_enabled();
  if (!state[0]) xtensa_coproc_enable(1 << 3);
  return 0;
}

static int fixture_vector_leave(const uint32_t *state)
{
  if (!state[0]) xtensa_coproc_disable(1 << 3);
  return 0;
}

static int fixture_affinity_get(uint32_t *mask)
{
  cpu_set_t native;
  int rc = sched_getaffinity(0, sizeof(native), &native);
  if (rc == 0) *mask = native;
  return rc;
}

static int fixture_affinity_set(uint32_t mask)
{
  cpu_set_t native = mask;
  return sched_setaffinity(0, sizeof(native), &native);
}
extern void camera_quantize_vector(const int16_t *input, int16_t *output,
                              const int16_t *reciprocal, const int16_t *correction)
  __attribute__((weak));

/* Independently check signed quantization across the DCT domain and varied
 * standard/custom quantization values before admitting a physical trial. */

extern void camera_dct_vector(int16_t *block, int16_t *scratch, const int16_t *matrix)
  __attribute__((weak));

static int fixture_dct_check(void)
{
    static const _Alignas(16) int16_t matrix[64] = {
    8192, 8192, 8192, 8192, 8192, 8192, 8192, 8192,
    11363, 9633, 6436, 2260, -2260, -6436, -9633, -11363,
    10703, 4433, -4433, -10703, -10703, -4433, 4433, 10703,
    9633, -2260, -11363, -6436, 6436, 11363, 2260, -9633,
    8192, -8192, -8192, 8192, 8192, -8192, -8192, 8192,
    6436, -11363, 2260, 9633, -9633, -2260, 11363, -6436,
    4433, -10703, 10703, -4433, -4433, 10703, -10703, 4433,
    2260, -6436, 9633, -11363, 11363, -9633, 6436, -2260,
};
    _Alignas(16) int16_t block[64], scratch[64];
    int16_t row[64], expected[64];
    uint32_t rng = 0x1398ac03;
    for (int trial = 0; trial < 128; ++trial) {
        for (int i = 0; i < 64; ++i) {
            rng = rng * 1664525u + 1013904223u;
            if (trial == 0) block[i] = -128;
            else if (trial == 1) block[i] = 127;
            else if (trial == 2) block[i] = (i % 2) ? 127 : -128;
            else if (trial == 3) block[i] = (i / 8 % 2) ? 127 : -128;
            else if (trial == 4) block[i] = ((i % 2) ^ (i / 8 % 2)) ? 127 : -128;
            else block[i] = (int16_t)((int)(rng >> 24) - 128);
        }
        for (int y = 0; y < 8; ++y) {
            for (int k = 0; k < 8; ++k) {
                int32_t sum = 0;
                for (int x = 0; x < 8; ++x)
                    sum += (int32_t)block[y * 8 + x] * matrix[k * 8 + x];
                row[k * 8 + y] = (int16_t)((sum + 1024) >> 11);
            }
        }
        for (int u = 0; u < 8; ++u) {
            for (int v = 0; v < 8; ++v) {
                int32_t sum = 0;
                for (int y = 0; y < 8; ++y)
                    sum += (int32_t)row[u * 8 + y] * matrix[v * 8 + y];
                expected[v * 8 + u] = (int16_t)((sum + 16384) >> 15);
            }
        }
        camera_dct_vector(block, scratch, matrix);
        if (memcmp(block, expected, sizeof(block)) != 0)
            return -10;
    }
    return 0;
}

int nxrs_stream_vector_check(void)
{
    if (camera_quantize_vector == NULL || camera_dct_vector == NULL) return INT_MIN;
    _Alignas(16) int16_t input[64], reciprocal[64], correction[64];
    _Alignas(16) struct {
        uint32_t before[4];
        int16_t output[64];
        uint32_t after[4];
    } result;
    uint32_t state[2];
    if (fixture_vector_enter(state) != 0) return -1;
    for (int batch = 0; batch < 257; ++batch) {
        for (int i = 0; i < 64; ++i) {
            int n = batch * 64 + i;
            int divisor = 8 * (1 + ((n * 97 + batch) % 2048));
            int factor = 32768 / divisor;
            int remainder = 32768 % divisor;
            int adjust = divisor / 2;
            if (remainder) {
                if (remainder <= adjust) adjust++;
                else factor++;
            }
            input[i] = (int16_t)((n % 16385) - 8192);
            reciprocal[i] = (int16_t)factor;
            correction[i] = (int16_t)adjust;
        }
        for (int j = 0; j < 4; ++j)
            result.before[j] = result.after[j] = 0x4f4e4d4c;
        memcpy(result.output, input, sizeof(input));
        camera_quantize_vector(result.output, result.output, reciprocal, correction);
        for (int i = 0; i < 64; ++i) {
            int x = input[i];
            int a = x < 0 ? -x : x;
            int q = ((a + correction[i]) * reciprocal[i]) >> 15;
            if (x < 0) q = -q;
            if (result.output[i] != q) {
                fixture_vector_leave(state);
                return batch * 64 + i + 1;
            }
        }
        for (int j = 0; j < 4; ++j)
            if (result.before[j] != 0x4f4e4d4c || result.after[j] != 0x4f4e4d4c) {
                fixture_vector_leave(state);
                return -2;
            }
    }
    int transform = fixture_dct_check();
    int restored = fixture_vector_leave(state);
    return transform != 0 ? transform : restored;
}



struct context_test {
    sem_t start;
    sem_t ready;
    sem_t release;
    uint32_t affinity;
    int error;
};

static void write_qr0(const uint32_t *words)
{
    __asm__ volatile("ee.vld.128.ip q0, %0, 0" : "+r"(words) :: "memory");
}

static int check_qr0(uint32_t value)
{
    _Alignas(16) uint32_t actual[4];
    uint32_t *ptr = actual;
    if (!fixture_vector_enabled()) return -1;
    __asm__ volatile("ee.vst.128.ip q0, %0, 0" : "+r"(ptr) :: "memory");
    for (int i = 0; i < 4; ++i)
        if (actual[i] != value + (uint32_t)i) return -1;
    return 0;
}

static void *context_worker(void *argument)
{
    struct context_test *test = argument;
    const _Alignas(16) uint32_t pattern[4] = {
        0x22220000, 0x22220001, 0x22220002, 0x22220003
    };
    uint32_t scope[2];
    if (fixture_affinity_set(test->affinity) != 0) test->error = 1;
    sem_wait(&test->start);
    if (fixture_vector_enabled()) test->error = 2;
    fixture_vector_enter(scope);
    write_qr0(pattern);
    sem_post(&test->ready);
    sem_wait(&test->release);
    if (check_qr0(pattern[0]) != 0) test->error = 3;
    fixture_vector_leave(scope);
    return 0;
}

/* Exercise both same-core task switching and migration with live CP state. */
int nxrs_stream_cp_context_check(void)
{
    struct context_test test = {0};
    pthread_t worker;
    uint32_t prior;
    int cpu = sched_getcpu();
    if (cpu < 0 || cpu >= 2 || fixture_affinity_get(&prior) != 0)
        return -1;
    test.affinity = 1u << cpu;
    if (fixture_affinity_set(test.affinity) != 0 ||
        sched_getcpu() != cpu) return -2;
    sem_init(&test.start, 0, 0);
    sem_init(&test.ready, 0, 0);
    sem_init(&test.release, 0, 0);
    int result = 0;
    if (pthread_create(&worker, 0, context_worker, &test) != 0) {
        result = -3;
    } else {
        const _Alignas(16) uint32_t pattern[4] = {
            0x11110000, 0x11110001, 0x11110002, 0x11110003
        };
        uint32_t scope[2];
        fixture_vector_enter(scope);
        write_qr0(pattern);
        sem_post(&test.start);
        sem_wait(&test.ready);
        if (check_qr0(pattern[0]) != 0) result = -4;
        else if (fixture_affinity_set(1u << (1 - cpu)) != 0 ||
                 sched_getcpu() != 1 - cpu ||
                 check_qr0(pattern[0]) != 0) result = -5;
        if (fixture_affinity_set(test.affinity) != 0 ||
            sched_getcpu() != cpu) result = -6;
        fixture_vector_leave(scope);
        sem_post(&test.release);
        pthread_join(worker, 0);
        if (test.error) result = test.error;
    }
    sem_destroy(&test.release);
    sem_destroy(&test.ready);
    sem_destroy(&test.start);
    if (fixture_affinity_set(prior) != 0) return -7;
    return result;
}

#else
int nxrs_stream_cp_context_check(void) { return INT_MIN; }
int nxrs_stream_vector_check(void) { return INT_MIN; }
#endif
