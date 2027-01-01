/* Exercise the pinned serial lower halves with migrating IRQ allocation
 * and independent USB serial/JTAG hardware status.
 */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <errno.h>
#include <stdio.h>
#include <string.h>
#include <sys/types.h>

#define OK 0
#define ESP_OK 0
#define DEBUGASSERT assert
#define ESP32S3_INT_PRIO_DEF 1
#define ESP_IRQ_TRIGGER_LEVEL 0

#define SOURCE 3
#define IRQ 4
#define CPUINT 7
#define RX_MASK 4u
#define TX_MASK 8u
#define SERIAL_MASK (RX_MASK | TX_MASK)
#define JTAG_MASK 16u

#ifdef USB_SERIAL
struct esp32s3_priv_s { uint8_t periph, irq; int cpu, cpuint; };
typedef struct esp32s3_priv_s serial_t;
#else
struct esp32s3_uart_s { uint8_t periph, irq, cpu, int_pri; int cpuint; };
typedef struct esp32s3_uart_s serial_t;
#endif

struct uart_dev_s { void *priv; };
typedef int (*xcpt_t)(int, void *, void *);
static int caller_cpu;
static bool migrate = true;
static int this_cpu(void) { return caller_cpu; }
static int esp32s3_interrupt(int irq, void *ctx, void *arg)
{ (void)irq; (void)ctx; (void)arg; return OK; }
static int uart_handler(int irq, void *ctx, void *arg)
{ return esp32s3_interrupt(irq, ctx, arg); }

static bool allocated, enabled, fail_allocate, fail_enable, fail_release;
static unsigned allocations, releases;
static uint32_t int_enable;
static int owner_cpu;

static int esp_setup_irq_get_cpu(int source, int priority, int type,
                                 xcpt_t handler, void *arg, int *owner)
{
  assert(source == SOURCE && priority == 1 && type == 0 && handler && arg);
  assert(!allocated);
  if (fail_allocate)
    {
      return -EAGAIN;
    }

  /* The caller took a blocking allocation and the SDK picked a different
   * CPU. It resumes on its original CPU after successful allocation.
   */

  owner_cpu = migrate ? 1 - caller_cpu : caller_cpu;
  *owner = owner_cpu;
  allocated = true;
  allocations++;
  return CPUINT;
}

static int esp_setup_irq(int source, int priority, int type,
                         xcpt_t handler, void *arg)
{
  int owner;
  return esp_setup_irq_get_cpu(source, priority, type, handler, arg, &owner);
}

static int esp_get_handle(int cpu, int irq)
{
  assert(irq == IRQ);
  return allocated && cpu == owner_cpu ? cpu + 1 : 0;
}

static int esp_intr_enable(int handle)
{
  if (handle != owner_cpu + 1 || fail_enable)
    {
      return -EIO;
    }

  assert(allocated && !enabled);
  enabled = true;
  return OK;
}

static void up_enable_irq(int irq)
{
  esp_intr_enable(esp_get_handle(this_cpu(), irq));
}

static void up_disable_irq(int irq)
{
  if (esp_get_handle(this_cpu(), irq))
    {
      enabled = false;
    }
}

static int esp_teardown_irq_on_cpu(int source, int owner)
{
  assert(source == SOURCE);
  if (!allocated || owner != owner_cpu)
    {
      return -ENOENT;
    }

  assert(!(int_enable & SERIAL_MASK));
  if (fail_release)
    {
      return -EIO;
    }

  allocated = enabled = false;
  releases++;
  return OK;
}

static void esp_teardown_irq(int source, int cpuint)
{
  assert(cpuint == CPUINT);
  esp_teardown_irq_on_cpu(source, this_cpu());
}

#ifdef USB_SERIAL
#define USB_SERIAL_JTAG_INT_ENA_REG 1
#define USB_SERIAL_JTAG_SERIAL_IN_EMPTY_INT_ENA TX_MASK
#define USB_SERIAL_JTAG_SERIAL_OUT_RECV_PKT_INT_ENA RX_MASK
#define USB_SERIAL_JTAG_EP1_CONF_REG 2
#define USB_SERIAL_JTAG_SERIAL_IN_EP_DATA_FREE 2u
#define USB_SERIAL_JTAG_WR_DONE 1u
#define USB_SERIAL_JTAG_EP1_REG 3
#define USB_SERIAL_JTAG_JFIFO_ST_REG 4
#define USB_SERIAL_JTAG_OUT_FIFO_EMPTY 64u

static bool packet_pending, jtag_empty = true;
static unsigned queued, commits;

static void modifyreg32(unsigned addr, uint32_t clear, uint32_t set)
{
  assert(addr == USB_SERIAL_JTAG_INT_ENA_REG);
  int_enable = (int_enable & ~clear) | set;
}

static uint32_t getreg32(unsigned addr)
{
  if (addr == USB_SERIAL_JTAG_JFIFO_ST_REG)
    {
      return jtag_empty ? USB_SERIAL_JTAG_OUT_FIFO_EMPTY : 0;
    }

  assert(addr == USB_SERIAL_JTAG_EP1_CONF_REG);
  return !packet_pending && queued < 64 ?
         USB_SERIAL_JTAG_SERIAL_IN_EP_DATA_FREE : 0;
}

static void putreg32(uint32_t value, unsigned addr)
{
  if (addr == USB_SERIAL_JTAG_EP1_REG)
    {
      assert(!packet_pending && queued < 64 && value <= UINT8_MAX);
      queued++;
      return;
    }

  assert(addr == USB_SERIAL_JTAG_EP1_CONF_REG &&
         value == USB_SERIAL_JTAG_WR_DONE && queued && !packet_pending);
  queued = 0;
  packet_pending = true;
  commits++;
}
#else
static void esp32s3_lowputc_disable_all_uart_int(serial_t *priv,
                                                uint32_t *previous)
{
  assert(priv && previous == NULL);
  int_enable = 0;
}
#endif

static void esp32s3_detach(struct uart_dev_s *dev);
static bool esp32s3_txready(struct uart_dev_s *dev);
/* FUNCTIONS */

static void assert_masked(void)
{
#ifdef USB_SERIAL
  assert(int_enable == JTAG_MASK);
#else
  assert(int_enable == 0);
#endif
}

static void arm_source(void)
{
  int_enable = SERIAL_MASK;
#ifdef USB_SERIAL
  int_enable |= JTAG_MASK;
#endif
}

static void assert_released(serial_t *state)
{
  assert(!allocated && !enabled && state->cpuint == -ENOMEM);
  assert_masked();
}

static int migration(struct uart_dev_s *dev, serial_t *state)
{
  assert(esp32s3_attach(dev) == OK);
  if (state->cpu != owner_cpu || !enabled)
    {
      puts("serial attach used caller CPU instead of allocator CPU");
      return 1;
    }

  arm_source();
  esp32s3_detach(dev);
  assert_released(state);
  assert(allocations == releases);
  return 0;
}

static int cross_core_close(struct uart_dev_s *dev, serial_t *state)
{
  migrate = false;
  assert(esp32s3_attach(dev) == OK && enabled);
  caller_cpu = 1;
  arm_source();
  esp32s3_detach(dev);
  if (allocated)
    {
      puts("serial close left its route on the allocating CPU");
      return 1;
    }

  assert_released(state);
  return 0;
}

static void recovery(struct uart_dev_s *dev, serial_t *state)
{
  fail_allocate = true;
  assert(esp32s3_attach(dev) == -EAGAIN && state->cpuint == -ENOMEM);
  assert(!allocated && !allocations);
  fail_allocate = false;

  arm_source();
  fail_enable = true;
  assert(esp32s3_attach(dev) == -EIO);
  assert_released(state);

  arm_source();
  fail_release = true;
  assert(esp32s3_attach(dev) == -EIO && allocated);
  assert(state->cpuint == CPUINT && state->cpu == owner_cpu);
  assert_masked();
  unsigned attempts = allocations;
  assert(esp32s3_attach(dev) == -EIO && allocations == attempts);
  fail_release = fail_enable = false;
  assert(esp32s3_attach(dev) == OK && enabled);

  arm_source();
  fail_release = true;
  esp32s3_detach(dev);
  assert(allocated && state->cpuint == CPUINT);
  assert_masked();
  attempts = allocations;
  assert(esp32s3_attach(dev) == -EIO && allocations == attempts);
  fail_release = false;

  for (unsigned cycle = 0; cycle < 200; cycle++)
    {
      assert(esp32s3_attach(dev) == OK && enabled);
      arm_source();
      esp32s3_detach(dev);
      assert_released(state);
    }

  assert(allocations == releases);
}

#ifdef USB_SERIAL
static int endpoint(struct uart_dev_s *dev)
{
  esp32s3_send(dev, 42);
  assert(packet_pending && commits == 1);
  if (esp32s3_txempty(dev))
    {
      puts("serial drain used unrelated JTAG FIFO status");
      return 1;
    }

  packet_pending = false;
  jtag_empty = false;
  assert(esp32s3_txempty(dev));

  uint8_t data[64] = {0};
  assert(esp32s3_sendbuf(dev, data, sizeof(data)) == 63);
  assert(packet_pending && commits == 2 && !esp32s3_txempty(dev));
  assert(esp32s3_sendbuf(dev, data + 63, 1) == 0 && commits == 2);
  packet_pending = false;
  assert(esp32s3_txempty(dev));
  assert(esp32s3_sendbuf(dev, data + 63, 1) == 1 && commits == 3);
  assert(!esp32s3_txempty(dev));
  packet_pending = false;
  assert(esp32s3_txempty(dev));
  return 0;
}
#endif

int main(int argc, char **argv)
{
  assert(argc == 2);
  serial_t state = { .periph = SOURCE, .irq = IRQ, .cpuint = -ENOMEM,
#ifndef USB_SERIAL
                     .int_pri = 1,
#endif
                   };
  struct uart_dev_s dev = { .priv = &state };

  if (!strcmp(argv[1], "migration"))
    {
      return migration(&dev, &state);
    }

  if (!strcmp(argv[1], "close"))
    {
      return cross_core_close(&dev, &state);
    }

#ifdef USB_SERIAL
  if (!strcmp(argv[1], "endpoint"))
    {
      return endpoint(&dev);
    }
#endif

  assert(!strcmp(argv[1], "recovery"));
  recovery(&dev, &state);
  return 0;
}
