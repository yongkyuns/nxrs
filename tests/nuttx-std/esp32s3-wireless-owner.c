/* SPDX-License-Identifier: MIT */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <errno.h>
#include <stdio.h>

#define CONFIG_ARCH_CHIP_ESP32S3 1
#define CONFIG_SMP 1
#define OK 0
#define ESP_OK 0
#define SWI_IRQ 3
#define SWI_PERIPH 3
#define ESP32S3_INT_PRIO_DEF 1
#define ESP_IRQ_TRIGGER_LEVEL 0
#define wlerr(...) ((void)0)
#define CPU_ZERO(mask) (*(mask) = 0)
#define CPU_SET(cpu, mask) (*(mask) |= 1u << (cpu))
#define CPU_EQUAL(a, b) (*(a) == *(b))

typedef uint32_t cpu_set_t;
typedef bool mutex_t;
struct list_node { bool initialized; };
/* TYPES */
static struct esp_wireless_priv_s g_esp_wireless_priv = { .cpuint = -1 };
static mutex_t g_wireless_lock;
static cpu_set_t affinity = 2;
static int cpu = 1;
static bool allocated, enabled, fail_pin, fail_allocate, fail_enable, fail_free;
static unsigned allocations, releases;

static int nxmutex_lock(mutex_t *lock)
{
  assert(!*lock);
  *lock = true;
  return OK;
}

static void nxmutex_unlock(mutex_t *lock)
{
  assert(*lock);
  *lock = false;
}

static int nxsched_get_affinity(int pid, size_t size, cpu_set_t *mask)
{
  assert(pid == 0 && size == sizeof(*mask));
  *mask = affinity;
  return OK;
}

static int nxsched_set_affinity(int pid, size_t size, const cpu_set_t *mask)
{
  assert(pid == 0 && size == sizeof(*mask));
  if (fail_pin && *mask == 1)
    {
      return -EINVAL;
    }
  affinity = *mask;
  cpu = affinity == 1 ? 0 : 1;
  return OK;
}

static int this_cpu(void) { return cpu; }
static int esp_swi_irq(int irq, void *context, void *arg)
{
  (void)irq;
  (void)context;
  (void)arg;
  return OK;
}

static int esp_setup_irq_get_cpu(int source, int priority, int type,
                                 int (*handler)(int, void *, void *),
                                 void *arg, int *owner)
{
  assert(source == SWI_PERIPH && priority == 1 && type == 0);
  assert(handler == esp_swi_irq && arg == NULL);
  assert(g_wireless_lock && cpu == 0 && affinity == 1 && !allocated);
  if (fail_allocate)
    {
      return -ENOMEM;
    }
  *owner = cpu;
  allocated = true;
  allocations++;
  return 5;
}

static int esp_get_handle(int owner, int irq)
{
  assert(owner == 0 && irq == SWI_IRQ && allocated);
  return 1;
}

static int esp_intr_enable(int handle)
{
  assert(handle == 1 && allocated && !enabled);
  assert(g_esp_wireless_priv.sc_list.initialized &&
         g_esp_wireless_priv.qc_list.initialized);
  if (fail_enable)
    {
      return -EIO;
    }
  enabled = true;
  return OK;
}

static int esp_intr_disable(int handle)
{
  assert(handle == 1 && allocated);
  enabled = false;
  return OK;
}

static int esp_teardown_irq_on_cpu(int source, int owner)
{
  assert(source == SWI_PERIPH && owner == 0 && allocated && !enabled);
  if (fail_free)
    {
      return -EIO;
    }
  allocated = false;
  releases++;
  return OK;
}

static void list_initialize(struct list_node *node) { node->initialized = true; }
/* FUNCTIONS */

int main(void)
{
  fail_pin = true;
  assert(esp_wireless_init() == -EINVAL && affinity == 2 && !allocated);
  fail_pin = false;
  fail_allocate = true;
  assert(esp_wireless_init() == -ENOMEM && affinity == 2 && !allocated);
  fail_allocate = false;
  fail_enable = true;
  assert(esp_wireless_init() == -EIO && affinity == 2 && !allocated);
  fail_enable = false;

  assert(esp_wireless_init() == OK && enabled && affinity == 2 && cpu == 1);
  assert(esp_wireless_init() == OK && allocations == 2);
  assert(esp_wireless_deinit() == OK && enabled);
  fail_free = true;
  assert(esp_wireless_deinit() == -EIO && allocated && !enabled);
  assert(esp_wireless_init() == -EIO && allocations == 2);
  fail_free = false;
  assert(esp_wireless_init() == OK && enabled && affinity == 2);
  assert(esp_wireless_deinit() == OK && !allocated);
  assert(allocations == releases && !g_wireless_lock);
  puts("ESP32-S3 wireless IRQ: affinity, shared users, rollback and retry pass");
  return 0;
}
