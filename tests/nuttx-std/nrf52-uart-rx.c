/* Exercise the native UART interrupt and receiver lifetime with register stubs. */
#include <assert.h>
#include <stdbool.h>
#include <stdint.h>
#include <errno.h>

#define OK 0
#define UART_INT_RXDRDY 4
#define NRF52_UART_TASKS_STARTRX_OFFSET 0
#define NRF52_UART_TASKS_STOPRX_OFFSET 4
#define NRF52_UART_INTENSET_OFFSET 8
#define NRF52_UART_INTENCLR_OFFSET 12

struct nrf52_dev_s { uintptr_t uartbase; int irq; };
struct uart_dev_s { void *priv; };

static bool receiver;
static bool masked = true;
static bool attached;
static bool irq_enabled;
static bool fail_attach;
static int starts;
static int stops;

static int nrf52_interrupt(int irq, void *context, void *arg)
{
  return 0;
}

static int irq_attach(int irq, int (*handler)(int, void *, void *), void *arg)
{
  if (fail_attach) return -EIO;
  attached = true;
  return OK;
}

static void irq_detach(int irq) { attached = false; }
static void up_enable_irq(int irq) { irq_enabled = true; }
static void up_disable_irq(int irq) { irq_enabled = false; }

static void putreg32(uint32_t value, uintptr_t reg)
{
  switch (reg)
    {
      case NRF52_UART_TASKS_STARTRX_OFFSET:
        assert(value == 1 && attached);
        receiver = true;
        starts++;
        break;
      case NRF52_UART_TASKS_STOPRX_OFFSET:
        assert(value == 1);
        receiver = false;
        stops++;
        break;
      case NRF52_UART_INTENSET_OFFSET:
      case NRF52_UART_INTENCLR_OFFSET:
        assert(value == UART_INT_RXDRDY);
        masked = reg == NRF52_UART_INTENCLR_OFFSET;
        break;
      default:
        assert(false);
    }
}

#include "nrf52-uart-rx-functions.h"

int main(void)
{
  struct nrf52_dev_s uart = {0, 1};
  struct uart_dev_s device = {&uart};

  fail_attach = true;
  assert(nrf52_attach(&device) == -EIO);
  assert(!receiver && !irq_enabled && starts == 0);
  fail_attach = false;
  for (int cycle = 0; cycle < 2; cycle++)
    {
      assert(nrf52_attach(&device) == OK);
      nrf52_rxint(&device, true);
      assert(receiver && attached && irq_enabled);
      for (int i = 0; i < 100; i++)
        {
          nrf52_rxint(&device, false);
          assert(receiver && masked);
          nrf52_rxint(&device, true);
          assert(receiver && !masked);
        }
      nrf52_detach(&device);
      assert(!receiver && masked && !attached && !irq_enabled);
      assert(starts == cycle + 1 && stops == cycle + 1);
    }
  return 0;
}
