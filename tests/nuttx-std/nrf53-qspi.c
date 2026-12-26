/* Register-model qualification of the pinned nRF53 QSPI lower half. */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <errno.h>

#define FAR
#define CODE
#define OK 0
#define FALSE false
#define DEBUGASSERT assert
#define spiinfo(...) ((void)0)
#define spierr(...) ((void)0)
#define aligned_data(n) __attribute__((aligned(n)))
#define ALIGN_UP(x, n) (((x) + (n) - 1) & ~((n) - 1))
#define MIN(x, y) ((x) < (y) ? (x) : (y))
#define NRF53_PCLK192M_FREQ 96000000
#define NRF53_QSPI_BASE 0x1000
#define NRF53_IRQ_QSPI 30
#define NRF53_QSPI0_SCK_PIN 1
#define NRF53_QSPI0_CSN_PIN 2
#define NRF53_QSPI0_IO0_PIN 3
#define NRF53_QSPI0_IO1_PIN 4
#define NRF53_QSPI0_IO2_PIN 5
#define NRF53_QSPI0_IO3_PIN 6
#define GPIO_DRIVE_H0H1 0x100
#define GPIO_PIN_DECODE(pin) ((pin) & 31)
#define GPIO_PORT_DECODE(pin) 0
#define CONFIG_NRF53_QSPI_RXDELAY 0
#define MSEC2TICK(ms) (ms)
#define SEM_PRIO_NONE 0
#define NXMUTEX_INITIALIZER false
#define SEM_INITIALIZER(n) (n)
typedef bool mutex_t;
typedef unsigned sem_t;
typedef unsigned irqstate_t;

#include "nrf53-qspi-registers.h"
#include "nrf53-qspi-api.h"

static uint32_t regs[0x700 / 4];
static uint8_t flash[4096];
static unsigned depth, starts, pins, posts;
static bool active, late, irq_enabled, fail_pin;
static int task;
static int (*handler)(int, void *, void *);
static void *handler_arg;

#define REG(offset) regs[(offset) / 4]

static void complete(void);
static void putreg32(uint32_t value, uint32_t address)
{
  unsigned offset = address - NRF53_QSPI_BASE;
  assert(offset < sizeof(regs) && offset % 4 == 0);
  assert(!active);
  REG(offset) = value;
  if (offset == NRF53_QSPI_TASKS_ACTIVATE_OFFSET ||
      offset == NRF53_QSPI_TASKS_READSTART_OFFSET ||
      offset == NRF53_QSPI_TASKS_WRITESTART_OFFSET ||
      offset == NRF53_QSPI_TASKS_ERASESTART_OFFSET ||
      offset == NRF53_QSPI_CINSTRCONF_OFFSET)
    {
      assert(depth && irq_enabled);
      active = true;
      task = offset;
      starts++;
    }
}

static uint32_t getreg32(uint32_t address)
{ return REG(address - NRF53_QSPI_BASE); }
static irqstate_t enter_critical_section(void) { return depth++; }
static void leave_critical_section(irqstate_t flags)
{ assert(depth == flags + 1); depth--; }
static int nxmutex_lock(mutex_t *lock) { assert(!*lock); *lock = true; return 0; }
static int nxmutex_unlock(mutex_t *lock) { assert(*lock); *lock = false; return 0; }
static int nxsem_trywait(sem_t *sem)
{ assert(depth); if (!*sem) return -EAGAIN; --*sem; return 0; }
static int nxsem_post(sem_t *sem) { ++*sem; ++posts; return 0; }
static int nxsem_set_protocol(sem_t *sem, int protocol)
{ assert(*sem == 0 && protocol == SEM_PRIO_NONE); return 0; }
static int nxsem_tickwait_uninterruptible(sem_t *sem, unsigned ticks)
{
  assert(!depth && ticks == 101 && active && !*sem);
  if (late) return -ETIMEDOUT;
  complete();
  assert(*sem == 1);
  --*sem;
  return 0;
}
static int irq_attach(int irq, int (*fn)(int, void *, void *), void *arg)
{ assert(irq == NRF53_IRQ_QSPI); handler = fn; handler_arg = arg; return 0; }
static void irq_detach(int irq) { assert(irq == NRF53_IRQ_QSPI); handler = NULL; }
static void up_enable_irq(int irq) { assert(irq == NRF53_IRQ_QSPI); irq_enabled = true; }
static void nrf53_clrpend(int irq) { assert(depth && irq == NRF53_IRQ_QSPI); }
static int nrf53_gpio_config(uint32_t pin)
{
  assert(pin);
  if (fail_pin && pins == 3) return -EIO;
  ++pins;
  return 0;
}
static void nrf53_gpio_unconfig(uint32_t pin) { assert(pin && pins); --pins; }
static void *kmm_malloc(size_t n) { return malloc(n); }
static void kmm_free(void *p) { free(p); }

#include "nrf53-qspi-implementation.h"

static void complete(void)
{
  unsigned addr, length;
  const uint32_t dma = (uintptr_t)g_qspi_dma;
  assert(active);
  if (task == NRF53_QSPI_TASKS_READSTART_OFFSET)
    {
      addr = REG(0x504);
      length = REG(0x50c);
      assert(REG(0x508) == dma);
      assert((addr | length | dma) % 4 == 0 && addr + length <= sizeof(flash));
      memcpy(g_qspi_dma, flash + addr, length);
    }
  else if (task == NRF53_QSPI_TASKS_WRITESTART_OFFSET)
    {
      /* Numeric register addresses are independent of the driver's names. */
      addr = REG(0x510);
      length = REG(0x518);
      assert(REG(0x514) == dma);
      assert((addr | length | dma) % 4 == 0 && addr + length <= sizeof(flash));
      memcpy(flash + addr, g_qspi_dma, length);
    }
  else if (task == NRF53_QSPI_CINSTRCONF_OFFSET)
    {
      REG(NRF53_QSPI_CINSTRDAT0_OFFSET) = 0x001728c2;
    }

  active = false;
  REG(NRF53_QSPI_EVENTS_READY_OFFSET) = 1;
  handler(NRF53_IRQ_QSPI, NULL, handler_arg);
}

int main(void)
{
  const struct nrf53_qspidev_s reset = g_qspi0_dev;
  fail_pin = true;
  assert(nrf53_qspi_initialize(0) == NULL && pins == 0 && !handler);
  fail_pin = false;
  struct qspi_dev_s *dev = nrf53_qspi_initialize(0);
  assert(dev && pins == 6 && starts == 1);
  assert(nrf53_qspi_initialize(0) == dev && starts == 1);
  assert(dev->ops->lock(dev, true) == 0);
  assert(dev->ops->setfrequency(dev, 7000000) <= 7000000);
  dev->ops->setmode(dev, QSPIDEV_MODE3);
  dev->ops->setmode(dev, QSPIDEV_MODE0);
  assert(!(REG(NRF53_QSPI_IFCONFIG1_OFFSET) & QSPI_IFCONFIG1_SPIMODE_3));

  uint8_t bytes[1025];
  memset(flash, 0x5a, sizeof(flash));
  for (unsigned i = 0; i < sizeof(bytes); ++i) bytes[i] = (uint8_t)i;
  struct qspi_meminfo_s mem =
    { .flags = QSPIMEM_WRITE | QSPIMEM_QUADIO, .cmd = 0x38,
      .addrlen = 3, .addr = 256, .buffer = bytes + 1, .buflen = 1024 };
  assert(dev->ops->memory(dev, &mem) == 0);
  assert(!memcmp(flash + 256, bytes + 1, 1024));
  mem.flags = QSPIMEM_QUADIO;
  mem.cmd = 0xeb;
  mem.addr = 257;
  mem.buflen = 1023;
  memset(bytes, 0, sizeof(bytes));
  assert(dev->ops->memory(dev, &mem) == 0);
  assert(!memcmp(flash + 257, bytes + 1, 1023));
  assert(bytes[0] == 0 && bytes[1024] == 0);

  late = true;
  mem.addr = 256;
  mem.buflen = 256;
  memset(bytes, 0xc3, sizeof(bytes));
  assert(dev->ops->memory(dev, &mem) == -ETIMEDOUT);
  assert(active && dev->ops->memory(dev, &mem) == -EBUSY);
  assert(dev->ops->lock(dev, false) == 0);
  assert(dev->ops->lock(dev, true) == -EBUSY);
  complete(); /* DMA only touches the retained static buffer. */
  assert(bytes[1] == 0xc3 && bytes[256] == 0xc3);
  late = false;
  assert(dev->ops->lock(dev, true) == 0);
  assert(dev->ops->memory(dev, &mem) == 0);
  assert(!memcmp(flash + 256, bytes + 1, 256));

  unsigned old_posts = posts, old_starts = starts;
  handler(NRF53_IRQ_QSPI, NULL, handler_arg);
  assert(posts == old_posts);
  mem.addrlen = 4;
  assert(dev->ops->memory(dev, &mem) == -EINVAL);
  mem.addrlen = 3;
  mem.flags = QSPIMEM_WRITE | QSPIMEM_QUADIO;
  mem.cmd = 0x38;
  mem.addr = 257;
  assert(dev->ops->memory(dev, &mem) == -EINVAL);
  assert(starts == old_starts);

  struct qspi_cmdinfo_s cmd =
    { .flags = QSPICMD_READDATA, .cmd = 0x9f, .buflen = 3, .buffer = bytes };
  assert(dev->ops->command(dev, &cmd) == 0);
  assert(bytes[0] == 0xc2 && bytes[1] == 0x28 && bytes[2] == 0x17);
  old_starts = starts;
  cmd.buflen = 9;
  assert(dev->ops->command(dev, &cmd) == -EINVAL);
  cmd.buflen = 1;
  cmd.flags = 0;
  assert(dev->ops->command(dev, &cmd) == -EINVAL);
  assert(starts == old_starts);
  assert(dev->ops->lock(dev, false) == 0);

  /* Fresh hardware activation that times out remains quarantined. */
  g_qspi0_dev = reset;
  pins = 0;
  late = true;
  assert(nrf53_qspi_initialize(0) == NULL && active);
  old_starts = starts;
  complete();
  late = false;
  assert(nrf53_qspi_initialize(0) == NULL && starts == old_starts);
  return 0;
}
