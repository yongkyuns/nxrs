/* SPDX-License-Identifier: MIT */
/* Native source model. Hardware reset, barrier and semaphore operations are
 * injected; the resource-table and callback lifecycle code is extracted.
 */
#include <assert.h>
#include <errno.h>
#include <pthread.h>
#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include <sys/types.h>
#include <time.h>

#define FAR
#define OK 0
#define CONFIG_RPTUN 1
#define CONFIG_RPTUN_PRIORITY 224
#define CONFIG_RPTUN_STACKSIZE 4096
#define RPMSG_NAME_SIZE 32
#define VIRTIO_RPMSG_CPUNAME_SIZE 32
#define VIRTIO_RPMSG_F_NS 0
#define VIRTIO_RPMSG_F_ACK 1
#define VIRTIO_RPMSG_F_BUFSZ 2
#define VIRTIO_RPMSG_F_CPUNAME 3
#define RSC_NOTIFY_ID_ANY UINT32_MAX
#define FW_RSC_U32_ADDR_ANY UINT32_MAX
#define RSC_VDEV 3
#define RSC_CARVEOUT 0
#define VIRTIO_ID_RPMSG 7
#define RPTUN_NOTIFY_ALL UINT32_MAX
#define VRINGS 2
#define VRING_ALIGN 8
#define VRING_NR 8
#define VRING_SIZE 512
#define CONFIG_RPTUN_CMD_TIMEOUT_MS 5000
#define VRING0_NOTIFYID RSC_NOTIFY_ID_ANY
#define VRING1_NOTIFYID RSC_NOTIFY_ID_ANY
#define ALIGN_UP(n,a) (((n)+(a)-1)&~((a)-1))
#define container_of(p,t,m) ((t *)((char *)(p)-offsetof(t,m)))
#define VRING_SHMEM ((uintptr_t)&g_shmem)
#define ipcerr(...) ((void)0)
static size_t model_strlcpy(char *dest, const char *src, size_t size)
{
  size_t len = strlen(src);
  if (size) { size_t copy = len < size - 1 ? len : size - 1; memcpy(dest, src, copy); dest[copy] = 0; }
  return len;
}
#undef strlcpy
#define strlcpy model_strlcpy

struct resource_table { uint32_t ver, num, reserved[2]; };
struct fw_rsc_config { uint32_t r2h_buf_size, h2r_buf_size; char host_cpuname[32], remote_cpuname[32]; };
struct rptun_rsc_s
{
  struct resource_table rsc_tbl_hdr;
  uint32_t offset[2];
  struct { uint32_t type, id, dfeatures, config_len, num_of_vrings; } rpmsg_vdev;
  struct { uint32_t align, num, notifyid; } rpmsg_vring0, rpmsg_vring1;
  struct fw_rsc_config config;
  struct { uintptr_t da, pa; uint32_t type, len; char name[32]; } carveout;
};
struct rptun_dev_s { const void *ops; };
typedef int (*rptun_callback_t)(void *, uint32_t);
typedef unsigned irqstate_t;
typedef struct { pthread_mutex_t lock; pthread_cond_t cv; int count; } sem_t;
#define SEM_INITIALIZER(n) {PTHREAD_MUTEX_INITIALIZER, PTHREAD_COND_INITIALIZER, n}
static sem_t g_nrf53_rx_sig = SEM_INITIALIZER(0), g_nrf53_rx_idle = SEM_INITIALIZER(0);
static sem_t entered = SEM_INITIALIZER(0), proceed = SEM_INITIALIZER(0), waiting = SEM_INITIALIZER(0);
static pthread_mutex_t critical = PTHREAD_MUTEX_INITIALIZER;
static _Thread_local unsigned depth;
static irqstate_t enter_critical_section(void)
{ assert(depth == 0); pthread_mutex_lock(&critical); return depth++; }
static void leave_critical_section(irqstate_t flags)
{ assert(depth == flags + 1); depth = flags; pthread_mutex_unlock(&critical); }
static int nxsem_post(sem_t *sem)
{ pthread_mutex_lock(&sem->lock); sem->count++; pthread_cond_signal(&sem->cv); pthread_mutex_unlock(&sem->lock); return 0; }
static int nxsem_get_value(sem_t *sem, int *count)
{ pthread_mutex_lock(&sem->lock); *count = sem->count; pthread_mutex_unlock(&sem->lock); return 0; }
static int nxsem_wait_uninterruptible(sem_t *sem)
{
  assert(depth == 0);
  if (sem == &g_nrf53_rx_idle) nxsem_post(&waiting);
  pthread_mutex_lock(&sem->lock);
  while (!sem->count) pthread_cond_wait(&sem->cv, &sem->lock);
  sem->count--;
  pthread_mutex_unlock(&sem->lock);
  return 0;
}

static bool force_timeout;
#ifndef CLOCK_MONOTONIC
#define CLOCK_MONOTONIC 1
#endif
static void clock_systime_timespec(struct timespec *ts)
{ clock_gettime(CLOCK_MONOTONIC, ts); }
static void clock_timespec_add(const struct timespec *a, const struct timespec *b, struct timespec *out)
{ long ns = a->tv_nsec + b->tv_nsec; *out = (struct timespec){a->tv_sec+b->tv_sec+ns/1000000000L, ns%1000000000L}; }
static int clock_timespec_compare(const struct timespec *a, const struct timespec *b)
{ return a->tv_sec == b->tv_sec ? (int)(a->tv_nsec-b->tv_nsec) : (a->tv_sec > b->tv_sec ? 1 : -1); }
static int nxsem_clockwait_uninterruptible(sem_t *sem, int clockid,
                                           const struct timespec *deadline)
{
  assert(clockid == CLOCK_MONOTONIC && deadline != NULL);
  return force_timeout ? -ETIMEDOUT : nxsem_wait_uninterruptible(sem);
}

#include "nrf53-rptun-types.h"
static struct nrf53_rptun_shmem_s g_shmem;
static struct nrf53_rptun_dev_s g_rptun_dev;
static unsigned dmb, dsb, releases, holds, gpio, workers, deletes;
static bool powered = true, worker_failed, init_failed;
static int g_nrf53_rptun_ops;
static void model_dmb(void)
{
#ifdef CONFIG_NRF53_APPCORE
  assert(g_shmem.base == 0);
  assert(g_shmem.rsc.rsc_tbl_hdr.num == 2 && g_shmem.rsc.rpmsg_vring1.num == 8);
  assert(g_shmem.rsc.config.h2r_buf_size == 512 && g_shmem.rsc.carveout.len != 0);
#endif
  dmb++;
}
#define UP_DMB() model_dmb()
#define UP_DSB() (dsb++)
static void nrf53_cpunet_power(bool enable)
{
  if (enable) { assert(g_shmem.base == (uintptr_t)&g_shmem && dmb > 0 && dsb > 0); releases++; }
  else holds++;
  powered = enable;
}
static void nrf53_board_gpio_cpunet_allow(void) { assert(!powered); gpio++; }
static void nrf53_ipc_init(void) {}
static void nrf53_rptun_ipc_app(struct nrf53_rptun_dev_s *dev) { (void)dev; }
static void nrf53_rptun_ipc_net(struct nrf53_rptun_dev_s *dev) { (void)dev; }
static int nrf53_rptun_thread(int argc, char **argv) { (void)argc; (void)argv; return 0; }
static int kthread_create(const char *name, int pri, int stack,
                          int (*entry)(int,char **), char **argv)
{
  (void)name; (void)pri; (void)stack; (void)entry; (void)argv;
  workers++;
  return worker_failed ? -EIO : 42;
}
static int rptun_initialize(struct rptun_dev_s *dev)
{ (void)dev; assert(workers && !worker_failed); return init_failed ? -EIO : 0; }
static void kthread_delete(pid_t pid) { assert(pid == 42); deletes++; }
#include "nrf53-rptun-functions.h"

static int receive(void *arg, uint32_t id)
{
  assert(arg == &g_rptun_dev && id == RPTUN_NOTIFY_ALL && depth == 0);
  nxsem_post(&entered);
  nxsem_wait_uninterruptible(&proceed);
  return 0;
}
static void *dispatch(void *arg) { nrf53_rptun_dispatch(arg); return NULL; }
static void *retire(void *arg)
{ assert(nrf53_rptun_register_callback(arg, NULL, NULL) == 0); return NULL; }

int main(void)
{
#ifdef CONFIG_NRF53_APPCORE
  nrf53_cpunet_boot();
  assert(!powered && holds == 1 && gpio == 1);
  worker_failed = true;
  assert(nrf53_rptun_init("netcore") < 0 && !powered);
  worker_failed = false; init_failed = true;
  assert(nrf53_rptun_init("netcore") < 0 && deletes == 1 && !powered);
  init_failed = false;
  assert(nrf53_rptun_init("netcore") == 0 && !powered);
  assert(nrf53_rptun_start(&g_rptun_dev.rptun) == -EINVAL);
  assert(nrf53_rptun_get_resource(&g_rptun_dev.rptun) == &g_shmem.rsc.rsc_tbl_hdr);
  assert(!powered && g_shmem.base == (uintptr_t)&g_shmem && dmb == 1);
  assert(nrf53_rptun_start(&g_rptun_dev.rptun) == 0 && powered && releases == 1);
  assert(nrf53_rptun_stop(&g_rptun_dev.rptun) == 0 && !powered && g_shmem.base == 0);
  assert(nrf53_rptun_get_resource(&g_rptun_dev.rptun) == &g_shmem.rsc.rsc_tbl_hdr);
  assert(dmb == 2);
#else
  assert(nrf53_rptun_get_resource(&g_rptun_dev.rptun) == NULL);
  assert(g_rptun_dev.shmem == NULL);
  g_shmem.base = (uintptr_t)&g_shmem;
  assert(nrf53_rptun_get_resource(&g_rptun_dev.rptun) == &g_shmem.rsc.rsc_tbl_hdr);
  assert(dmb == 1);
#endif
  nrf53_rptun_wake(); nrf53_rptun_wake();
  assert(g_nrf53_rx_sig.count == 1);
  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, receive, &g_rptun_dev) == 0);
  assert(g_nrf53_rx_sig.count == 1);
  nxsem_wait_uninterruptible(&g_nrf53_rx_sig);
  pthread_t rx, stop;
  assert(pthread_create(&rx, NULL, dispatch, &g_rptun_dev) == 0);
  nxsem_wait_uninterruptible(&entered);
  assert(pthread_create(&stop, NULL, retire, &g_rptun_dev.rptun) == 0);
  nxsem_wait_uninterruptible(&waiting);
  irqstate_t flags = enter_critical_section();
  assert(g_rptun_dev.callback_active && g_rptun_dev.callback == NULL);
  leave_critical_section(flags);
  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, NULL, NULL) == -EBUSY);
  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, receive, &g_rptun_dev) == -EBUSY);
  nxsem_post(&proceed);
  assert(pthread_join(rx, NULL) == 0 && pthread_join(stop, NULL) == 0);
  assert(!g_rptun_dev.callback_active && !g_rptun_dev.retiring);
  nrf53_rptun_dispatch(&g_rptun_dev);

  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, receive, &g_rptun_dev) == 0);
  assert(pthread_create(&rx, NULL, dispatch, &g_rptun_dev) == 0);
  nxsem_wait_uninterruptible(&entered);
  force_timeout = true;
  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, NULL, NULL) == -ETIMEDOUT);
  assert(g_rptun_dev.retiring && !g_rptun_dev.retire_waiter);
  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, receive, &g_rptun_dev) == -EBUSY);
  nxsem_post(&proceed);
  assert(pthread_join(rx, NULL) == 0);
  force_timeout = false;
  assert(nrf53_rptun_register_callback(&g_rptun_dev.rptun, NULL, NULL) == 0);
  assert(!g_rptun_dev.retiring);
  return 0;
}
