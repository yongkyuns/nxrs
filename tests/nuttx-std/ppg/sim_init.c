/* MAX86141 SPI/FIFO and active-low GPIO model for NuttX SIM. */
#include <nuttx/config.h>
#include <nuttx/arch.h>
#include <nuttx/sched.h>
#include <nuttx/ioexpander/gpio.h>
#include <nuttx/irq.h>
#include <nuttx/mutex.h>
#include <nuttx/spi/spi.h>
#include <nuttx/spi/spi_transfer.h>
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

static bool g_irq_enabled;
static bool g_low;
static bool g_running;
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
  memset(g_registers, 0, sizeof(g_registers));
  g_registers[0xff] = 0x25;
  g_samples = 0;
  g_running = false;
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

/* The test controller injects one real conversion at a time. The GPIO upper
 * half timestamps the falling edge. No Rust service callback is involved. */
int ppg_fixture_push(uint32_t sample, uint64_t *observed_us)
{
  irqstate_t flags = enter_critical_section();
  if (!g_running || g_registers[0x10] != 0x80 ||
      g_registers[WATERMARK] != 124 || g_registers[FIFO_CONFIG] != 0x0c ||
      g_registers[0x02] != 0xaa || g_registers[0x11] != 0x0b ||
      g_registers[0x12] != 8 || g_registers[0x23] != 32 ||
      g_registers[0x20] != 1)
    {
      leave_critical_section(flags);
      return -EINVAL;
    }

  struct timespec now;
  clock_gettime(CLOCK_MONOTONIC, &now);
  *observed_us = (uint64_t)now.tv_sec * 1000000 + now.tv_nsec / 1000;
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
              g_irq.register_count == 0 && g_irq.fds[0] == NULL;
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
      g_running = (value & 2) == 0;
      if (!g_running)
        {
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

int ppg_sim_init(int argc, char *argv[])
{
  int ret = ppg_fixture_register();
  return ret < 0 ? ret : nsh_main(argc, argv);
}
