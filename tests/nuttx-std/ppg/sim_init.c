/* MAX86141 SPI/FIFO and active-low GPIO model for NuttX SIM. */
#include <nuttx/config.h>
#include <nuttx/arch.h>
#include <nuttx/clock.h>
#include <nuttx/sched.h>
#include <nuttx/ioexpander/gpio.h>
#include <nuttx/irq.h>
#include <nuttx/mutex.h>
#include <nuttx/spi/spi.h>
#include <nuttx/spi/spi_transfer.h>
#include <nuttx/wdog.h>
#include <errno.h>
#include <stdint.h>
#include <string.h>
#include <time.h>

#define STATUS       0x00
#define OVF          0x06
#define COUNT        0x07
#define FIFO         0x08
#define WATERMARK    0x09
#define FIFO_CONFIG  0x0a
#define SYSTEM       0x0d
#define CAPACITY     128
#define SAMPLE_US    19989 /* 655 cycles at 32768 Hz, the 50 Hz setting. */

static bool g_irq_enabled;
static bool g_low;
static bool g_running;
static bool g_clocked;
static bool g_clocked_irq;
static struct wdog_s g_sample_timer;
static uint64_t g_next_sample_us;
static pin_interrupt_t g_handler;
static uint8_t g_registers[256];
static uint32_t g_fifo[CAPACITY];
static unsigned g_head;
static unsigned g_count;
static unsigned g_samples;
static unsigned g_overflow;
static mutex_t g_spi_lock = NXMUTEX_INITIALIZER;
static struct gpio_dev_s g_irq;

static int read_pin(struct gpio_dev_s *dev, bool *high)
{
  irqstate_t flags = enter_critical_section();
  *high = !g_low;
  leave_critical_section(flags);
  return 0;
}

static int attach_pin(struct gpio_dev_s *dev, pin_interrupt_t callback)
{
  irqstate_t flags = enter_critical_section();
  g_handler = callback;
  leave_critical_section(flags);
  return 0;
}

static int enable_pin(struct gpio_dev_s *dev, bool enable)
{
  irqstate_t flags = enter_critical_section();
  g_irq_enabled = enable;
  leave_critical_section(flags);
  return 0;
}

static const struct gpio_operations_s g_irq_ops =
{
  .go_read = read_pin,
  .go_attach = attach_pin,
  .go_enable = enable_pin,
};

static struct gpio_dev_s g_irq =
{
  .gp_pintype = GPIO_INTERRUPT_FALLING_PIN,
  .gp_ops = &g_irq_ops,
};

static void assert_irq(void)
{
  g_registers[STATUS] = 0x80;
  bool falling = !g_low;
  g_low = true;
  if (falling && g_irq_enabled && g_handler != NULL)
    {
      g_handler(&g_irq, 0);
    }
}

static void clear_fifo(void)
{
  g_head = 0;
  g_count = 0;
  g_overflow = 0;
  g_registers[STATUS] = 0;
  g_low = false;
}

static void reset_sensor(void)
{
  if (WDOG_ISACTIVE(&g_sample_timer))
    {
      wd_cancel(&g_sample_timer);
    }
  memset(g_registers, 0, sizeof(g_registers));
  g_registers[0xff] = 0x25;
  g_samples = 0;
  g_running = false;
  g_next_sample_us = 0;
  clear_fifo();
}

static void append(uint32_t word)
{
  if (g_count == CAPACITY)
    {
      g_overflow = 1;
      return;
    }
  g_fifo[(g_head + g_count) % CAPACITY] = word;
  g_count++;
}

static uint64_t monotonic_us(void)
{
  struct timespec now;
  clock_systime_timespec(&now);
  return (uint64_t)now.tv_sec * 1000000 + now.tv_nsec / 1000;
}

static void push_sample(uint32_t sample)
{
  unsigned previous = g_count;
  append((1u << 19) | (sample & 0x7ffffu));
  if (++g_samples % 8 == 0)
    {
      /* Exercise the 19-bit raw marker rollover. */
      append((31u << 19) | ((0x7fff0u + g_samples) & 0x7ffffu));
    }
  if (previous < 4 && g_count >= 4)
    {
      assert_irq();
    }
}

/* One second of synthetic optical intensity at the nominal sample rate. */
static const uint32_t g_pulse[50] =
{
  0x30000u, 0x32015u, 0x33faau, 0x35e3du, 0x37b54u, 0x39679u, 0x3af3eu, 0x3c540u,
  0x3d825u, 0x3e7a2u, 0x3f378u, 0x3fb77u, 0x3ff7eu, 0x3ff7eu, 0x3fb77u, 0x3f378u,
  0x3e7a2u, 0x3d825u, 0x3c540u, 0x3af3eu, 0x39679u, 0x37b54u, 0x35e3du, 0x33faau,
  0x32015u, 0x30000u, 0x2dfeau, 0x2c055u, 0x2a1c2u, 0x284abu, 0x26986u, 0x250c1u,
  0x23abfu, 0x227dau, 0x2185du, 0x20c87u, 0x20488u, 0x20081u, 0x20081u, 0x20488u,
  0x20c87u, 0x2185du, 0x227dau, 0x23abfu, 0x250c1u, 0x26986u, 0x284abu, 0x2a1c2u,
  0x2c055u, 0x2dfeau,
};

static bool configured(void)
{
  return g_running && g_registers[0x10] == 0x80 &&
         g_registers[WATERMARK] == 124 && g_registers[FIFO_CONFIG] == 0x0c &&
         g_registers[0x02] == 0xaa && g_registers[0x11] == 0x0b &&
         g_registers[0x12] == 8 && g_registers[0x23] == 32 &&
         g_registers[0x20] == 1;
}

/* Periodic tests observe autonomous conversions on the device clock. A late
 * test task cannot compress or skip sample epochs; undrained FIFO overflows
 * remain observable. The loop is bounded by the actual FIFO capacity. */
static void fill_clocked_fifo(void)
{
  if (!g_clocked || !configured())
    {
      return;
    }
  uint64_t now = monotonic_us();
  while (g_next_sample_us <= now && !g_overflow)
    {
      push_sample(g_pulse[g_samples % 50]);
      g_next_sample_us += SAMPLE_US;
    }
}

/* A fixture-only kernel timer observes the autonomous conversion clock and
 * raises the real GPIO lower-half interrupt. Delayed observations still retain
 * all conversion epochs until the modeled FIFO overflows. */
static void clocked_irq_tick(wdparm_t arg)
{
  (void)arg;
  irqstate_t flags = enter_critical_section();
  fill_clocked_fifo();
  if (g_running && !g_overflow &&
      wd_start(&g_sample_timer, MSEC2TICK(5), clocked_irq_tick, 0) < 0)
    {
      g_overflow = 1;
      assert_irq();
    }
  leave_critical_section(flags);
}

/* The test controller injects one real conversion at a time. The GPIO upper
 * half timestamps the falling edge. No Rust service callback is involved. */
int ppg_fixture_push(uint32_t sample, uint64_t *observed_us)
{
  irqstate_t flags = enter_critical_section();
  if (g_clocked || !configured())
    {
      leave_critical_section(flags);
      return -EINVAL;
    }

  *observed_us = monotonic_us();
  push_sample(sample);
  leave_critical_section(flags);
  return 0;
}

int ppg_fixture_overflow(void)
{
  irqstate_t flags = enter_critical_section();
  if (!g_running)
    {
      leave_critical_section(flags);
      return -EINVAL;
    }
  g_overflow = 1;
  assert_irq();
  leave_critical_section(flags);
  return 0;
}

bool ppg_fixture_idle(void)
{
  irqstate_t flags = enter_critical_section();
  bool idle = !g_running && g_count == 0 && !g_irq_enabled &&
              g_irq.register_count == 0 && g_irq.fds[0] == NULL &&
              !WDOG_ISACTIVE(&g_sample_timer);
  leave_critical_section(flags);
  return idle;
}

static void worker_stack(struct tcb_s *tcb, void *arg)
{
  size_t *usage = arg;
  if (strcmp(get_task_name(tcb), "ppg") == 0)
    {
      usage[0] = tcb->adj_stack_size;
      usage[1] = up_check_tcbstack(tcb, tcb->adj_stack_size);
    }
}

void ppg_fixture_worker_stack(size_t usage[2])
{
  usage[0] = 0;
  usage[1] = 0;
  nxsched_foreach(worker_stack, usage);
}

static void write_reg(uint8_t reg, uint8_t value)
{
  if (reg == SYSTEM && (value & 1) != 0)
    {
      reset_sensor();
      return;
    }
  if (reg == FIFO_CONFIG && (value & 0x10) != 0)
    {
      clear_fifo();
      value &= ~0x10;
    }
  if (reg == SYSTEM)
    {
      bool running = (value & 2) == 0;
      if (g_clocked && running && !g_running)
        {
          g_next_sample_us = monotonic_us() + SAMPLE_US;
          if (g_clocked_irq &&
              wd_start(&g_sample_timer, MSEC2TICK(5), clocked_irq_tick, 0) < 0)
            {
              g_overflow = 1;
              assert_irq();
            }
        }
      g_running = running;
      if (!g_running)
        {
          if (WDOG_ISACTIVE(&g_sample_timer))
            {
              wd_cancel(&g_sample_timer);
            }
          g_registers[STATUS] = 0;
          g_low = false;
        }
    }
  g_registers[reg] = value;
}

static uint8_t read_reg(uint8_t reg)
{
  if (reg == COUNT)
    {
      fill_clocked_fifo();
      return g_count;
    }
  if (reg == OVF)
    {
      return g_overflow;
    }
  uint8_t value = g_registers[reg];
  if (reg == STATUS)
    {
      g_registers[STATUS] = 0;
      g_low = false;
    }
  return value;
}

static int spi_lock(struct spi_dev_s *dev, bool lock)
{
  return lock ? nxmutex_lock(&g_spi_lock) : nxmutex_unlock(&g_spi_lock);
}

static void select_chip(struct spi_dev_s *dev, uint32_t devid, bool selected)
{
}

static uint32_t frequency(struct spi_dev_s *dev, uint32_t hz)
{
  return hz;
}

static void mode(struct spi_dev_s *dev, enum spi_mode_e requested)
{
}

static void bits(struct spi_dev_s *dev, int nbits)
{
}

static void exchange(struct spi_dev_s *dev, const void *tx, void *rx,
                     size_t nwords)
{
  const uint8_t *in = tx;
  uint8_t *out = rx;
  irqstate_t flags = enter_critical_section();
  memset(out, 0, nwords);
  if (nwords == 3 && in[1] == 0)
    {
      write_reg(in[0], in[2]);
    }
  else if (nwords == 3 && in[1] == 0x80 && in[0] != FIFO)
    {
      out[2] = read_reg(in[0]);
    }
  else if (nwords > 2 && in[1] == 0x80 && in[0] == FIFO &&
           (nwords - 2) % 3 == 0 && (nwords - 2) / 3 <= g_count)
    {
      for (unsigned offset = 2; offset < nwords; offset += 3)
        {
          uint32_t word = g_fifo[g_head];
          out[offset] = word >> 16;
          out[offset + 1] = word >> 8;
          out[offset + 2] = word;
          g_head = (g_head + 1) % CAPACITY;
          g_count--;
          g_overflow = 0;
        }
      g_registers[STATUS] = 0;
      g_low = false;
    }
  else
    {
      /* An invalid transfer must not masquerade as a valid optical word. */
      memset(out, 0xff, nwords);
    }
  leave_critical_section(flags);
}

static const struct spi_ops_s g_spi_ops =
{
  .lock = spi_lock,
  .select = select_chip,
  .setfrequency = frequency,
  .setmode = mode,
  .setbits = bits,
  .exchange = exchange,
};
static struct spi_dev_s g_spi = { .ops = &g_spi_ops };

int nsh_main(int argc, char *argv[]);

int ppg_fixture_register(void)
{
  reset_sensor();
  int ret = spi_register(&g_spi, 0);
  if (ret >= 0)
    {
      ret = gpio_pin_register_byname(&g_irq, "gpio-sim-ppg");
    }
  return ret;
}

int ppg_fixture_register_clocked(void)
{
  g_clocked = true;
  return ppg_fixture_register();
}

int ppg_fixture_register_clocked_irq(void)
{
  g_clocked_irq = true;
  return ppg_fixture_register_clocked();
}

int ppg_sim_init(int argc, char *argv[])
{
  int ret = ppg_fixture_register();
  return ret < 0 ? ret : nsh_main(argc, argv);
}
