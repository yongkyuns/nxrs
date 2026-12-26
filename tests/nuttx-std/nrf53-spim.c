/* Execute the patched SPI sequence helper and nRF53 driver using a register
 * model. The actual SPI vtable and register declarations are extracted from
 * the pinned source, with the RTOS and hardware boundaries replaced here.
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

#define FAR
#define CODE
#define OK 0
#define CONFIG_SPI_EXCHANGE 1
#define CONFIG_NRF53_SPI2_MASTER 1
#define CONFIG_PM 1
#ifndef LEGACY_POLLED
#define CONFIG_SPI_EXCHANGE_CHECKED 1
#define CONFIG_NRF53_SPI_MASTER_INTERRUPTS 1
#define CONFIG_NRF53_SPI_MASTER_TIMEOUT_MS 10
#endif
#define NRF53_SPIM2_BASE 0x1000
#define NRF53_SPIM4_BASE 0x2000
#define NRF53_IRQ_SERIAL2 27
#define BOARD_SPI2_SCK_PIN 15
#define BOARD_SPI2_MOSI_PIN 13
#define BOARD_SPI2_MISO_PIN 14
#define GPIO_PIN_DECODE(p) (p)
#define GPIO_PORT_DECODE(p) 1
#define aligned_data(n) __attribute__((aligned(n)))
#define DEBUGASSERT(x) assert(x)
#define DEBUGPANIC() abort()
#define UP_DMB() ((void)0)
#define spiinfo(...) ((void)0)
#define spierr(...) ((void)0)
#define spiwarn(...) ((void)0)
#define USEC_PER_SEC 1000000u
#define USEC2TICK(us) (((us) + 999) / 1000)
#define MSEC2TICK(ms) (ms)
#define SEM_PRIO_NONE 0

typedef unsigned irqstate_t;
typedef uint32_t useconds_t;
typedef unsigned nrf53_pinset_t;
typedef bool mutex_t;
typedef unsigned sem_t;
#define NXMUTEX_INITIALIZER false
#define SEM_INITIALIZER(n) (n)
enum pm_state_e { PM_NORMAL, PM_STANDBY, PM_SLEEP };
struct pm_callback_s
{
  int (*prepare)(struct pm_callback_s *, int, enum pm_state_e);
  void (*notify)(struct pm_callback_s *, int, enum pm_state_e);
};

#include "spim-spi-contract.h"
#include "spim-sequence-contract.h"
#include "nrf53-spim-registers.h"

static uint32_t regs[0x600 / 4];
static uint32_t interrupt_mask;
static unsigned critical, starts, stops, posts, waits, pins;
static uint32_t pin_mask, fail_pin;
static unsigned select_edges, deselect_edges, delays;
static bool dma_active, irq_enabled, in_irq, selected, fail_irq;
static int (*irqhandler)(int, void *, void *);
static void *irqarg;

#define REG(offset) regs[(offset) / 4]

static void putreg32(uint32_t value, uint32_t address)
{
  uint32_t offset = address - NRF53_SPIM2_BASE;
  assert(offset < sizeof(regs) && offset % 4 == 0);
  if (offset == NRF53_SPIM_TASK_START_OFFSET)
    {
      assert(!dma_active && critical && irq_enabled && selected);
      assert(interrupt_mask & SPIM_INT_END);
      dma_active = true;
      starts++;
    }
  else if (offset == NRF53_SPIM_TASK_STOP_OFFSET)
    {
      assert(critical && !in_irq);
      stops++;
    }
  else if (offset == NRF53_SPIM_INTENSET_OFFSET)
    {
      interrupt_mask |= value;
    }
  else if (offset == NRF53_SPIM_INTENCLR_OFFSET)
    {
      interrupt_mask &= ~value;
    }
  else
    {
      if (offset == NRF53_SPIM_ENABLE_OFFSET && value == SPIM_ENABLE_DIS)
        assert(!dma_active);
      if (offset == NRF53_SPIM_TXDPTR_OFFSET || offset == NRF53_SPIM_RXDPTR_OFFSET ||
          offset == NRF53_SPIM_TXDMAXCNT_OFFSET || offset == NRF53_SPIM_RXDMAXCNT_OFFSET ||
          offset == NRF53_SPIM_CONFIG_OFFSET || offset == NRF53_SPIM_FREQUENCY_OFFSET)
        assert(!dma_active);
      REG(offset) = value;
    }
}

static uint32_t getreg32(uint32_t address)
{
  uint32_t offset = address - NRF53_SPIM2_BASE;
  assert(offset < sizeof(regs) && offset % 4 == 0);
  return REG(offset);
}

static irqstate_t enter_critical_section(void) { return critical++; }
static void leave_critical_section(irqstate_t flags)
{ assert(critical == flags + 1); critical--; }
static int nxmutex_lock(mutex_t *lock) { assert(!*lock); *lock = true; return 0; }
static int nxmutex_unlock(mutex_t *lock) { assert(*lock); *lock = false; return 0; }
static bool nxmutex_is_locked(mutex_t *lock) { return *lock; }
static int nxsem_trywait(sem_t *sem)
{ assert(critical); if (!*sem) return -EAGAIN; (*sem)--; return 0; }
static int nxsem_set_protocol(sem_t *sem, int proto)
{ (void)sem; assert(proto == SEM_PRIO_NONE); return 0; }
static int nxsem_post(sem_t *sem)
{ assert(in_irq && *sem == 0); (*sem)++; posts++; return 0; }
static int nxsem_tickwait_uninterruptible(sem_t *, uint32_t);
static void nrf53_clrpend(int irq) { assert(irq == NRF53_IRQ_SERIAL2); }
static int nrf53_gpio_config(uint32_t pin)
{
  assert(pin >= 13 && pin <= 15 && !(pin_mask & (1u << pin)));
  pin_mask |= 1u << pin; pins++;
  return pin == fail_pin ? -EINVAL : 0;
}
static int nrf53_gpio_unconfig(uint32_t pin)
{
  assert(pins && pin >= 13 && pin <= 15 && (pin_mask & (1u << pin)));
  pin_mask &= ~(1u << pin); pins--;
  return 0;
}
static void nrf53_gpio_write(uint32_t pin, bool value) { assert(pin == 13 || pin == 15); (void)value; }
static int irq_attach(int irq, int (*handler)(int, void *, void *), void *arg)
{
  assert(irq == NRF53_IRQ_SERIAL2 && !irqhandler && !dma_active);
  if (fail_irq) return -EIO;
  irqhandler = handler; irqarg = arg; return 0;
}
static void up_enable_irq(int irq) { assert(irq == NRF53_IRQ_SERIAL2 && irqhandler); irq_enabled = true; }
static void nxsched_usleep(useconds_t delay) { assert(delay); delays++; }
static void nrf53_spi2select(struct spi_dev_s *dev, uint32_t id, bool on);
static uint8_t nrf53_spi2status(struct spi_dev_s *dev, uint32_t id);
#ifdef LEGACY_POLLED
static bool nrf53_easydma_valid(uint32_t addr) { return addr != 0; }
#endif

#include "nrf53-spim-implementation.h"
#include "spim-sequence-implementation.h"

static void nrf53_spi2select(struct spi_dev_s *dev, uint32_t id, bool on)
{
  assert(dev == &g_spi2dev.spidev && id == SPIDEV_USER(0) && g_spi2dev.lock);
  if (on && !selected) { assert(!dma_active); select_edges++; }
  if (!on && selected) deselect_edges++;
  selected = on;
}
static uint8_t nrf53_spi2status(struct spi_dev_s *dev, uint32_t id)
{ (void)dev; (void)id; return SPI_STATUS_PRESENT; }

#ifdef LEGACY_POLLED
int main(void)
{
  struct spi_dev_s *dev = nrf53_spibus_initialize(2);
  assert(dev && !irq_enabled && pins == 3);
  assert(nrf53_spibus_initialize(2) == dev && pins == 3);
  return 0;
}
#else

enum action { END_OK, END_BAD_TX, END_BAD_RX, STOP_UNEXPECTED, STALE_IRQ,
              TIMEOUT, CANCEL, STOP_OK };
static enum action script[4];
static unsigned next_action, action_count;
static const uint8_t *tx_expected;
static uint8_t *rx_original;
static size_t tx_seen, rx_seen;

static void prepare(enum action first, enum action second, unsigned count)
{
  script[0] = first; script[1] = second;
  next_action = 0; action_count = count;
  tx_expected = NULL; rx_original = NULL; tx_seen = rx_seen = 0;
}
static void interrupt(void)
{
  assert(irq_enabled && irqhandler && !critical && !in_irq);
  in_irq = true;
  assert(irqhandler(NRF53_IRQ_SERIAL2, NULL, irqarg) == 0);
  in_irq = false;
}
static void terminal(enum action action)
{
  size_t tx = REG(NRF53_SPIM_TXDMAXCNT_OFFSET);
  size_t rx = REG(NRF53_SPIM_RXDMAXCNT_OFFSET);
  assert(dma_active && tx <= SPIM_DMA_CHUNK && rx <= SPIM_DMA_CHUNK);
  assert(REG(NRF53_SPIM_TXDPTR_OFFSET) == (uint32_t)(uintptr_t)g_spi2_dma.tx);
  assert(REG(NRF53_SPIM_RXDPTR_OFFSET) == (uint32_t)(uintptr_t)g_spi2_dma.rx);
  if (tx_expected)
    assert(memcmp(g_spi2_dma.tx, tx_expected + tx_seen, tx) == 0);
  tx_seen += tx;
  if (rx) memset(g_spi2_dma.rx, (int)(0x80 + rx_seen / SPIM_DMA_CHUNK), rx);
  rx_seen += rx;
  if (rx_original) assert(rx_original[rx_seen - rx] == 0x3f);
  REG(NRF53_SPIM_TXDAMOUNT_OFFSET) = tx - (action == END_BAD_TX && tx != 0);
  REG(NRF53_SPIM_RXDMAMOUNT_OFFSET) = rx - (action == END_BAD_RX && rx != 0);
  REG(NRF53_SPIM_EVENTS_END_OFFSET) = 1;
  if (action == STOP_OK || action == STOP_UNEXPECTED)
    REG(NRF53_SPIM_EVENTS_STOPPED_OFFSET) = 1;
  dma_active = false;
  interrupt();
}
static int nxsem_tickwait_uninterruptible(sem_t *sem, uint32_t delay)
{
  assert(!critical && !in_irq && g_spi2dev.lock && selected);
  assert(delay && next_action < action_count);
  waits++;
  enum action action = script[next_action++];
  if (action == TIMEOUT) return -ETIMEDOUT;
  if (action == CANCEL) return -ECANCELED;
  if (action == STALE_IRQ) { interrupt(); assert(*sem == 0); action = END_OK; }
  if (action == STOP_OK)
    {
      /* STOP may assert END first with incomplete amounts. No post until
       * the subsequent STOPPED event, or both together.
       */
      REG(NRF53_SPIM_EVENTS_END_OFFSET) = 1;
      interrupt();
      assert(*sem == 0 && dma_active);
    }
  terminal(action);
  assert(*sem == 1);
  (*sem)--;
  return 0;
}

static int transfer(struct spi_dev_s *dev, struct spi_trans_s *trans, uint8_t count)
{
  struct spi_sequence_s seq = {.dev = SPIDEV_USER(0), .mode = SPIDEV_MODE0,
                               .nbits = 8, .ntrans = count, .frequency = 2000000,
                               .trans = trans};
  int ret = spi_transfer(dev, &seq);
  assert(!g_spi2dev.lock && !selected);
  return ret;
}

static void normal_and_short(struct spi_dev_s *dev)
{
  uint8_t tx[260], rx[260];
  memset(tx, 0xd2, sizeof(tx)); memset(rx, 0x3f, sizeof(rx));
  struct spi_trans_s trans = {.deselect = true, .nwords = 256, .txbuffer = tx, .rxbuffer = rx};
  prepare(END_OK, END_OK, 1);
  tx_expected = tx; rx_original = rx;
  assert(transfer(dev, &trans, 1) == 0);
  assert(starts == 1 && posts == 1 && stops == 0 && waits == 1);
  assert(select_edges == 1 && deselect_edges == 1 && rx[255] == 0x80);
  assert(nrf53_spibus_initialize(2) == dev && pins == 3);
  memset(rx, 0x3f, sizeof(rx)); trans.nwords = sizeof(tx);
  prepare(STALE_IRQ, END_OK, 2); tx_expected = tx; rx_original = rx;
  assert(transfer(dev, &trans, 1) == 0 && starts == 3 && posts == 3 && stops == 0);
  assert(rx[255] == 0x80 && rx[256] == 0x81 && select_edges == 2 && deselect_edges == 2);

  memset(rx, 0x3f, sizeof(rx)); trans.nwords = 64;
  prepare(END_BAD_TX, END_OK, 1);
  assert(transfer(dev, &trans, 1) == -EIO && rx[0] == 0x3f);
  prepare(END_BAD_RX, END_OK, 1);
  assert(transfer(dev, &trans, 1) == -EIO && rx[0] == 0x3f);
  prepare(STOP_UNEXPECTED, END_OK, 1);
  assert(transfer(dev, &trans, 1) == -EIO && rx[0] == 0x3f);

  struct spi_trans_s pair[] = {trans, trans};
  pair[0].deselect = false; pair[0].delay = 10;
  unsigned before = starts;
  prepare(END_BAD_RX, END_OK, 1);
  assert(transfer(dev, pair, 2) == -EIO && starts == before + 1 && delays == 0);
  trans.txbuffer = NULL;
  prepare(END_OK, END_OK, 1);
  assert(transfer(dev, &trans, 1) == 0 && REG(NRF53_SPIM_TXDMAXCNT_OFFSET) == 0);
  trans.txbuffer = tx; trans.rxbuffer = NULL;
  prepare(END_OK, END_OK, 1);
  assert(transfer(dev, &trans, 1) == 0 && REG(NRF53_SPIM_RXDMAXCNT_OFFSET) == 0);
}

static void cancellation_and_quarantine(struct spi_dev_s *dev)
{
  uint8_t tx[64], rx[64];
  memset(tx, 0xd2, sizeof(tx)); memset(rx, 0x3f, sizeof(rx));
  struct spi_trans_s trans = {.nwords = sizeof(tx), .txbuffer = tx, .rxbuffer = rx};
  unsigned prior = stops;
  prepare(TIMEOUT, STOP_OK, 2);
  assert(transfer(dev, &trans, 1) == -ETIMEDOUT && stops == prior + 1 && !dma_active);
  prepare(CANCEL, CANCEL, 2);
  assert(transfer(dev, &trans, 1) == -ECANCELED && dma_active && stops == prior + 2);
  unsigned before = starts;
  assert(transfer(dev, &trans, 1) == -EBUSY && starts == before);
  assert(nrf53_spibus_initialize(2) == NULL);
  assert(g_pm_callbacks.prepare(&g_pm_callbacks, 0, PM_SLEEP) == -EBUSY);
  g_pm_callbacks.notify(&g_pm_callbacks, 0, PM_SLEEP);
  assert(dma_active && pins == 3 && REG(NRF53_SPIM_ENABLE_OFFSET) == SPIM_ENABLE_EN);
  terminal(STOP_OK);
  for (unsigned i = 0; i < sizeof(rx); i++) assert(rx[i] == 0x3f);
  prepare(END_OK, END_OK, 1);
  assert(transfer(dev, &trans, 1) == 0 && rx[0] == 0x80);
  assert(g_pm_callbacks.prepare(&g_pm_callbacks, 0, PM_SLEEP) == 0);
  g_pm_callbacks.notify(&g_pm_callbacks, 0, PM_SLEEP);
  assert(pins == 0 && REG(NRF53_SPIM_ENABLE_OFFSET) == SPIM_ENABLE_DIS);
  fail_pin = BOARD_SPI2_MOSI_PIN;
  g_pm_callbacks.notify(&g_pm_callbacks, 0, PM_NORMAL);
  assert(pins == 0 && REG(NRF53_SPIM_ENABLE_OFFSET) == SPIM_ENABLE_DIS);
  assert(transfer(dev, &trans, 1) == -ENODEV);
  assert(nrf53_spibus_initialize(2) == NULL);
  fail_pin = 0;
  g_pm_callbacks.notify(&g_pm_callbacks, 0, PM_NORMAL);
  assert(pins == 3 && REG(NRF53_SPIM_ENABLE_OFFSET) == SPIM_ENABLE_EN);
  prepare(END_OK, END_OK, 1);
  assert(transfer(dev, &trans, 1) == 0);
}

/* A controller which implements only the old void exchange is unchanged. */
static bool legacy_locked, legacy_selected, reject_legacy_lock;
static int legacy_exchanges, legacy_unlock_error;
static int legacy_lock(struct spi_dev_s *dev, bool lock)
{
  if (lock && reject_legacy_lock) return -EBUSY;
  assert(legacy_locked != lock); legacy_locked = lock;
  return lock ? 0 : legacy_unlock_error;
}
static void legacy_select(struct spi_dev_s *dev, uint32_t devid, bool on)
{ assert(legacy_locked); legacy_selected = on; }
static uint32_t legacy_frequency(struct spi_dev_s *dev, uint32_t freq)
{ assert(legacy_locked); return freq; }
static void legacy_exchange(struct spi_dev_s *dev, const void *tx, void *rx, size_t nwords)
{ assert(legacy_locked && legacy_selected); legacy_exchanges++; }
static const struct spi_ops_s legacy_ops = {
  .lock = legacy_lock, .select = legacy_select, .setfrequency = legacy_frequency,
  .exchange = legacy_exchange,
};
static void legacy_fallback(void)
{
  struct spi_dev_s dev = {&legacy_ops};
  struct spi_trans_s trans = {.nwords = 1, .deselect = true};
  struct spi_sequence_s seq = {.ntrans = 1, .trans = &trans, .frequency = 1000000, .nbits = 8};
  reject_legacy_lock = true;
  assert(spi_transfer(&dev, &seq) == -EBUSY && !legacy_selected && legacy_exchanges == 0);
  reject_legacy_lock = false;
  assert(spi_transfer(&dev, &seq) == 0 && legacy_exchanges == 1 && !legacy_locked);
  legacy_unlock_error = -EIO;
  assert(spi_transfer(&dev, &seq) == -EIO && !legacy_selected && !legacy_locked);
}
int main(void)
{
  fail_pin = BOARD_SPI2_MISO_PIN;
  assert(nrf53_spibus_initialize(2) == NULL && pins == 0 && !irqhandler);
  assert(REG(NRF53_SPIM_ENABLE_OFFSET) == SPIM_ENABLE_DIS);
  fail_pin = 0;
  fail_irq = true;
  assert(nrf53_spibus_initialize(2) == NULL && pins == 0 && !irq_enabled);
  fail_irq = false;
  struct spi_dev_s *dev = nrf53_spibus_initialize(2);
  assert(dev && pins == 3 && irq_enabled);
  normal_and_short(dev);
  cancellation_and_quarantine(dev);
  legacy_fallback();
  puts("nRF53 SPIM checked exchange, DMA retirement and legacy fallback passed");
  return 0;
}
#endif
