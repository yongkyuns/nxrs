/* Model the actual pinned TWIM driver.  Only the register/RTOS boundaries
 * are replaced; the native transfer planner, ISR and lifetime run unchanged.
 */
#include <assert.h>
#include <errno.h>
#include <inttypes.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/types.h>

#define OK 0
#define CONFIG_NRF53_I2C1_MASTER 1
#define CONFIG_NRF53_I2C_MASTER_COPY_BUF_SIZE 128
#define CONFIG_NRF53_I2C_MASTER_TIMEOUT_MS 50
#define BOARD_I2C1_SCL_PIN 3
#define BOARD_I2C1_SDA_PIN 2
#define NRF53_TWIM1_BASE 0x1000
#define NRF53_IRQ_SERIAL1 25
#define GPIO_PIN_DECODE(p) (p)
#define GPIO_PORT_DECODE(p) 1
#define USEC_PER_SEC 1000000ull
#define USEC2TICK(us) (((us) + 999) / 1000)
#define MSEC2TICK(ms) (ms)
#define aligned_data(n) __attribute__((aligned(n)))
#define DEBUGASSERT(x) assert(x)
#define DEBUGPANIC() abort()
#define i2cinfo(...) ((void)0)
#define i2cerr(...) ((void)0)
#define I2C_M_READ 1
#define I2C_M_TEN 2
#define I2C_M_NOSTOP 0x40
#define I2C_M_NOSTART 0x80
#define SEM_PRIO_NONE 0

typedef unsigned irqstate_t;
typedef bool mutex_t;
typedef unsigned sem_t;
#define NXMUTEX_INITIALIZER false
#define SEM_INITIALIZER(n) (n)
struct i2c_master_s;
struct i2c_msg_s
{
  uint32_t frequency;
  uint16_t addr, flags;
  uint8_t *buffer;
  ssize_t length;
};
struct i2c_ops_s
{
  int (*transfer)(struct i2c_master_s *, struct i2c_msg_s *, int);
};
struct i2c_master_s { const struct i2c_ops_s *ops; };

#include "nrf53-twim-registers.h"

static uint32_t regs[0x600 / 4];
static unsigned critical, starts, stops, posts, waits, allocations, frees;
static unsigned pins, expected_starts;
static bool dma_active, irq_enabled, in_irq;
static bool fail_alloc, fail_irq;
static void *owned_heap;
static size_t owned_size;
static int (*irqhandler)(int, void *, void *);
static void *irqarg;

#define REG(offset) regs[(offset) / 4]

static void putreg32(uint32_t val, uint32_t address)
{
  uint32_t offset = address - NRF53_TWIM1_BASE;
  assert(offset < sizeof(regs) && offset % 4 == 0);
  if (offset == NRF53_TWIM_TASKS_STARTTX_OFFSET ||
      offset == NRF53_TWIM_TASKS_STARTRX_OFFSET)
    {
      assert(!dma_active && critical && irq_enabled);
      assert((REG(NRF53_TWIM_INTEN_OFFSET) & TWIM_INT_STOPPED) != 0);
      dma_active = true;
      starts++;
      expected_starts = offset;
    }
  else if (offset == NRF53_TWIM_TASKS_STOP_OFFSET)
    {
      assert(dma_active && (critical || in_irq));
      stops++;
    }
  else if (offset == NRF53_TWIM_INTENSET_OFFSET)
    {
      REG(NRF53_TWIM_INTEN_OFFSET) |= val;
    }
  else if (offset == NRF53_TWIM_INTENCLR_OFFSET)
    {
      REG(NRF53_TWIM_INTEN_OFFSET) &= ~val;
    }
  else if (offset == NRF53_TWIM_ERRORSRC_OFFSET)
    {
      REG(offset) &= ~val;
    }
  else
    {
      if (offset == NRF53_TWIM_ENABLE_OFFSET && val == TWIM_ENABLE_DIS)
        {
          assert(!dma_active);
        }
      if (offset == NRF53_TWIM_TXDPTR_OFFSET || offset == NRF53_TWIM_RXDPTR_OFFSET ||
          offset == NRF53_TWIM_TXDMAXCNT_OFFSET || offset == NRF53_TWIM_RXDMAXCNT_OFFSET)
        {
          assert(!dma_active);
        }
      REG(offset) = val;
    }
}

static uint32_t getreg32(uint32_t address)
{
  uint32_t offset = address - NRF53_TWIM1_BASE;
  assert(offset < sizeof(regs) && offset % 4 == 0);
  return REG(offset);
}

static irqstate_t enter_critical_section(void) { return critical++; }
static void leave_critical_section(irqstate_t old)
{ assert(critical == old + 1); critical--; }
static int nxmutex_lock(mutex_t *mutex) { assert(!*mutex); *mutex = true; return 0; }
static int nxmutex_unlock(mutex_t *mutex) { assert(*mutex); *mutex = false; return 0; }
static int nxsem_trywait(sem_t *sem)
{ assert(critical); if (!*sem) return -EAGAIN; (*sem)--; return 0; }
static int nxsem_set_protocol(sem_t *sem, int proto)
{ (void)sem; assert(proto == SEM_PRIO_NONE); return 0; }
static int nxsem_post(sem_t *sem) { assert(in_irq && *sem == 0); (*sem)++; posts++; return 0; }
static int nxsem_tickwait_uninterruptible(sem_t *sem, uint32_t delay);
static void nrf53_clrpend(int irq) { assert(irq == NRF53_IRQ_SERIAL1); }
static int nrf53_gpio_config(uint32_t pin) { assert(pin == 2 || pin == 3); pins++; return 0; }
static int nrf53_gpio_unconfig(uint32_t pin) { assert(pins && (pin == 2 || pin == 3)); pins--; return 0; }
static int irq_attach(int irq, int (*handler)(int, void *, void *), void *arg)
{
  assert(irq == NRF53_IRQ_SERIAL1 && !irqhandler && !dma_active);
  if (fail_irq) return -EIO;
  irqhandler = handler; irqarg = arg; return 0;
}
static void irq_detach(int irq)
{ assert(irq == NRF53_IRQ_SERIAL1 && !dma_active && !irq_enabled); irqhandler = NULL; }
static void up_enable_irq(int irq) { assert(irq == NRF53_IRQ_SERIAL1 && irqhandler); irq_enabled = true; }
static void up_disable_irq(int irq) { assert(irq == NRF53_IRQ_SERIAL1 && !dma_active); irq_enabled = false; }
static void *kmm_malloc(size_t bytes)
{
  assert(!owned_heap && !in_irq && !dma_active);
  if (fail_alloc) return NULL;
  owned_heap = malloc(bytes); assert(owned_heap);
  owned_size = bytes; allocations++; return owned_heap;
}
static void kmm_free(void *ptr)
{
  assert(ptr == owned_heap && !dma_active && !in_irq);
  free(ptr); owned_heap = NULL; owned_size = 0; frees++;
}

#ifdef CONFIG_I2C_POLLED
static bool nrf53_easydma_valid(uint32_t addr) { return addr != 0; }
#endif

#include "nrf53-twim-implementation.h"

#ifdef CONFIG_I2C_POLLED
int main(void)
{
  struct i2c_master_s *dev = nrf53_i2cbus_initialize(1);
  assert(dev && pins == 2 && !irq_enabled);
  assert(nrf53_i2cbus_uninitialize(dev) == 0 && pins == 0);
  return 0;
}
#else

static uint8_t *dma_ptr(uint32_t address, size_t len)
{
  uint8_t *base = owned_heap ? owned_heap : g_nordic_twim1_dma;
  size_t capacity = owned_heap ? owned_size : sizeof(g_nordic_twim1_dma);
  uint32_t offset = address - (uint32_t)(uintptr_t)base;
  assert(offset <= capacity && len <= capacity - offset);
  return base + offset;
}

static void interrupt(void)
{
  assert(irq_enabled && irqhandler && !critical && !in_irq);
  in_irq = true;
  assert(irqhandler(NRF53_IRQ_SERIAL1, NULL, irqarg) == 0);
  in_irq = false;
}

static void stopped(bool short_read, bool short_write, bool error)
{
  size_t rx = REG(NRF53_TWIM_RXDMAXCNT_OFFSET);
  size_t tx = REG(NRF53_TWIM_TXDMAXCNT_OFFSET);
  assert(dma_active);
  if (rx)
    memset(dma_ptr(REG(NRF53_TWIM_RXDPTR_OFFSET), rx), 0xa5, rx);
  REG(NRF53_TWIM_TXDAMOUNT_OFFSET) = tx - (short_write && tx != 0);
  REG(NRF53_TWIM_RXDAMOUNT_OFFSET) = rx - (short_read && rx != 0);
  REG(NRF53_TWIM_EVENTS_LASTRX_OFFSET) = 1;
  REG(NRF53_TWIM_EVENTS_LASTTX_OFFSET) = 1;
  REG(NRF53_TWIM_EVENTS_STOPPED_OFFSET) = 1;
  if (error)
    {
      REG(NRF53_TWIM_ERRORSRC_OFFSET) = TWIM_ERRORSRC_DNACK;
      REG(NRF53_TWIM_EVENTS_ERROR_OFFSET) = 1;
    }
  dma_active = false;
  interrupt();
}

enum action { COMPLETE, NACK, STOP_SHORTCUT_NACK, COMBINED, BAD_RX, BAD_TX, TIMEOUT, CANCEL, STALE };
static enum action actions[4];
static unsigned script_length, script_position;
static uint32_t expected_shorts;
static const uint8_t *expected_tx;
static size_t expected_txlen;

static void script(enum action first, enum action second, unsigned length)
{
  actions[0] = first; actions[1] = second;
  script_length = length; script_position = 0;
  expected_shorts = 0; expected_tx = NULL; expected_txlen = 0;
}

static int nxsem_tickwait_uninterruptible(sem_t *sem, uint32_t delay)
{
  assert(!critical && !in_irq && delay && script_position < script_length);
  assert(g_nordic_twim1_priv.lock);
  waits++;
  enum action next = actions[script_position++];
  if (expected_shorts)
    assert(REG(NRF53_TWIM_SHORTS_OFFSET) == expected_shorts);
  if (expected_tx)
    {
      assert(REG(NRF53_TWIM_TXDMAXCNT_OFFSET) == expected_txlen);
      uint8_t *data = dma_ptr(REG(NRF53_TWIM_TXDPTR_OFFSET), expected_txlen);
      assert(data != expected_tx && memcmp(data, expected_tx, expected_txlen) == 0);
    }
  if (next == TIMEOUT) { assert(!*sem); return -ETIMEDOUT; }
  if (next == CANCEL) { assert(!*sem); return -ECANCELED; }
  if (next == STALE)
    {
      interrupt();                 /* NVIC pending with no new event. */
      assert(!*sem);
    }
  if (next == NACK || next == STOP_SHORTCUT_NACK)
    {
      unsigned prior = stops;
      bool shortcut = next == STOP_SHORTCUT_NACK;
      if (shortcut) REG(NRF53_TWIM_EVENTS_LASTRX_OFFSET) = 1;
      REG(NRF53_TWIM_EVENTS_ERROR_OFFSET) = 1;
      REG(NRF53_TWIM_ERRORSRC_OFFSET) = TWIM_ERRORSRC_ANACK;
      interrupt();
      assert(*sem == 0 && dma_active && stops == prior + !shortcut);
      interrupt();                 /* No second STOP or completion. */
      assert(*sem == 0 && stops == prior + !shortcut);
    }
  stopped(next == BAD_RX, next == BAD_TX, next == COMBINED);
  assert(*sem == 1);
  (*sem)--;
  return 0;
}

static struct i2c_msg_s message(uint16_t flags, uint8_t *buffer, ssize_t length)
{ return (struct i2c_msg_s){400000, 0x68, flags, buffer, length}; }

static void test_transfers(struct i2c_master_s *dev)
{
  uint8_t tx[64], rx[64];
  memset(tx, 0x7c, sizeof(tx)); memset(rx, 0, sizeof(rx));
  struct i2c_msg_s pair[] = {message(I2C_M_NOSTOP, tx, 64), message(I2C_M_READ, rx, 64)};
  script(COMPLETE, COMPLETE, 1);
  expected_shorts = TWIM_SHORTS_LASTTX_STARTRX | TWIM_SHORTS_LASTRX_STOP;
  expected_tx = tx; expected_txlen = 64;
  assert(dev->ops->transfer(dev, pair, 2) == 0);
  assert(starts == 1 && stops == 0 && posts == 1 && waits == 1 && allocations == 0);
  for (unsigned i = 0; i < sizeof(rx); i++) assert(rx[i] == 0xa5);
  pair[0] = message(I2C_M_NOSTOP | I2C_M_READ, rx, 64);
  pair[1] = message(0, tx, 64);
  script(STALE, COMPLETE, 1);
  expected_shorts = TWIM_SHORTS_LASTRX_STARTTX | TWIM_SHORTS_LASTTX_STOP;
  assert(dev->ops->transfer(dev, pair, 2) == 0 && starts == 2 && posts == 2);
  assert(expected_starts == NRF53_TWIM_TASKS_STARTRX_OFFSET);

  struct i2c_msg_s concat[] = {message(0, tx, 8), message(I2C_M_NOSTART, tx + 8, 8)};
  script(COMPLETE, COMPLETE, 1);
  expected_shorts = TWIM_SHORTS_LASTTX_STOP;
  expected_tx = tx; expected_txlen = 16;
  assert(dev->ops->transfer(dev, concat, 2) == 0 && starts == 3 && posts == 3);
  concat[1].flags = 0; concat[1].frequency = 100000;
  script(COMPLETE, COMPLETE, 2);
  assert(dev->ops->transfer(dev, concat, 2) == 0 && starts == 5 && posts == 5);
  assert(REG(NRF53_TWIM_FREQUENCY_OFFSET) == TWIM_FREQUENCY_100KBPS);
  struct i2c_msg_s scan = message(0, NULL, 0);
  script(COMPLETE, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &scan, 1) == 0 && stops == 1 && starts == 6);

  unsigned before = starts;
  concat[1].flags = I2C_M_NOSTOP;  /* Bad later group: no earlier bus access. */
  assert(dev->ops->transfer(dev, concat, 2) < 0 && starts == before);
  concat[0].flags = I2C_M_NOSTOP; concat[1].flags = 0; concat[1].frequency = 400000;
  assert(dev->ops->transfer(dev, concat, 2) == -ENOTSUP && starts == before);
  concat[1].flags = I2C_M_NOSTART | I2C_M_READ;
  assert(dev->ops->transfer(dev, concat, 2) < 0 && starts == before);
  concat[1].length = 65536;
  assert(dev->ops->transfer(dev, concat, 2) < 0 && starts == before);
}

static void test_errors(struct i2c_master_s *dev)
{
  uint8_t data[64];
  struct i2c_msg_s read = message(I2C_M_READ, data, sizeof(data));
  unsigned prior = posts;
  memset(data, 0x3f, sizeof(data));
  script(NACK, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &read, 1) == -ENXIO && posts == prior + 1);
  script(STOP_SHORTCUT_NACK, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &read, 1) == -ENXIO && posts == prior + 2);
  script(COMBINED, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &read, 1) == -ENXIO && posts == prior + 3);
  script(BAD_RX, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &read, 1) == -EIO && posts == prior + 4);
  uint8_t reg = 3;
  struct i2c_msg_s pair[] = {message(I2C_M_NOSTOP, &reg, 1), read};
  script(BAD_TX, COMPLETE, 1);
  assert(dev->ops->transfer(dev, pair, 2) == -EIO);
  for (unsigned i = 0; i < sizeof(data); i++) assert(data[i] == 0x3f);
  script(TIMEOUT, COMPLETE, 2);
  assert(dev->ops->transfer(dev, &read, 1) == -ETIMEDOUT && !dma_active);
  script(CANCEL, COMPLETE, 2);
  assert(dev->ops->transfer(dev, &read, 1) == -ECANCELED && !dma_active);
  script(TIMEOUT, TIMEOUT, 2);
  assert(dev->ops->transfer(dev, &read, 1) == -ETIMEDOUT && dma_active);
  assert(dev->ops->transfer(dev, &read, 1) == -EBUSY);
  stopped(false, false, false); /* Late STOP with the permanent DMA buffer. */
  for (unsigned i = 0; i < sizeof(data); i++) assert(data[i] == 0x3f);
  script(COMPLETE, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &read, 1) == 0 && data[0] == 0xa5);
}

static void test_quarantine(struct i2c_master_s *dev)
{
  uint8_t data[200];
  memset(data, 0x3f, sizeof(data));
  struct i2c_msg_s read = message(I2C_M_READ, data, sizeof(data));
  fail_alloc = true;
  assert(dev->ops->transfer(dev, &read, 1) == -ENOMEM && !g_nordic_twim1_priv.lock);
  fail_alloc = false;
  script(CANCEL, CANCEL, 2);
  assert(dev->ops->transfer(dev, &read, 1) == -ECANCELED && dma_active);
  assert(owned_heap && allocations == 1 && frees == 0);
  unsigned before = starts;
  assert(dev->ops->transfer(dev, &read, 1) == -EBUSY && starts == before);
  assert(nrf53_i2cbus_uninitialize(dev) == -EBUSY && irq_enabled && pins == 2);
  assert(nrf53_i2cbus_initialize(1) == NULL && dma_active);
  stopped(false, false, false);      /* Late DMA accesses only owned memory. */
  assert(owned_heap && allocations == 1 && frees == 0);
  for (unsigned i = 0; i < sizeof(data); i++) assert(data[i] == 0x3f);
  assert(nrf53_i2cbus_uninitialize(dev) == 0 && !irq_enabled && pins == 0);
  assert(!owned_heap && frees == 1);
  dev = nrf53_i2cbus_initialize(1); assert(dev);
  script(COMPLETE, COMPLETE, 1);
  assert(dev->ops->transfer(dev, &read, 1) == 0 && data[0] == 0xa5);
  assert(allocations == 2 && frees == 2);
  assert(nrf53_i2cbus_uninitialize(dev) == 0);
}

int main(void)
{
  fail_irq = true;
  assert(nrf53_i2cbus_initialize(1) == NULL && pins == 0 && !irq_enabled);
  fail_irq = false;
  struct i2c_master_s *dev = nrf53_i2cbus_initialize(1);
  assert(dev && pins == 2 && irq_enabled);
  test_transfers(dev);
  test_errors(dev);
  test_quarantine(dev);
  puts("nRF53 TWIM repeated starts, DMA completion and quarantine passed");
  return 0;
}

#endif /* CONFIG_I2C_POLLED */
