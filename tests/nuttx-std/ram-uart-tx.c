/* Exercise the RAM UART DMA publication boundary with a concurrent writer. */
#include <assert.h>
#include <stddef.h>
#include <stdbool.h>
#include <stdint.h>

#define FAR
#define atomic_set(ptr, value) (*(ptr) = (value))
#define atomic_set_release(ptr, value) atomic_set(ptr, value)

typedef unsigned int sbuf_size_t;
typedef unsigned int irqstate_t;
struct uart_buffer_s
{
  volatile sbuf_size_t head, tail;
  sbuf_size_t size;
  char *buffer;
};
struct uart_dmaxfer_s
{
  char *buffer, *nbuffer;
  size_t length, nlength, nbytes;
};
struct uart_dev_s
{
  struct uart_buffer_s xmit;
  struct uart_dmaxfer_s dmatx;
  void *priv;
};
typedef struct uart_dev_s uart_dev_t;
struct uart_rambuf_s { int wroff; };
struct uart_ram_s { struct uart_rambuf_s *tx; };
static unsigned int critical_depth;
static sbuf_size_t appended_head;
static irqstate_t enter_critical_section(void) { return critical_depth++; }
static void leave_critical_section(irqstate_t flags)
{
  assert(critical_depth == flags + 1);
  critical_depth = flags;
}
static void uart_datasent(uart_dev_t *dev) { (void)dev; }
static void uart_ram_dmasend(uart_dev_t *dev);
static void uart_dmasend(uart_dev_t *dev)
{
  /* The serial writer publishes more bytes after the DMA lengths were
   * reserved, before the lower half publishes the shared write offset.
   */
  dev->xmit.head = appended_head;
#ifndef EXPECT_BASELINE_DUPLICATE
  assert(critical_depth > 0);
#endif
  uart_ram_dmasend(dev);
}

#include "ram-uart-tx-functions.h"

static void check(sbuf_size_t tail, sbuf_size_t head, sbuf_size_t next)
{
  char buffer[16];
  struct uart_rambuf_s tx = { .wroff = tail };
  struct uart_ram_s ram = { .tx = &tx };
  uart_dev_t dev = { .xmit = { .head = head, .tail = tail,
                             .size = sizeof(buffer), .buffer = buffer },
                     .priv = &ram };
  appended_head = next;
  uart_ram_dmatxavail(&dev);
  size_t first = (head + sizeof(buffer) - tail) % sizeof(buffer);
  assert(dev.dmatx.length + dev.dmatx.nlength == first);
#ifdef EXPECT_BASELINE_DUPLICATE
  /* The receiver sees extra bytes which the DMA bookkeeping never retires. */
  assert(tx.wroff == (int)next && tx.wroff != (int)head);
#else
  assert(tx.wroff == (int)head);
#endif
  dev.dmatx.nbytes = dev.dmatx.length + dev.dmatx.nlength;
  uart_xmitchars_done(&dev);
  assert(dev.xmit.tail == head);
  uart_ram_dmatxavail(&dev);
  assert(dev.dmatx.length + dev.dmatx.nlength ==
         (next + sizeof(buffer) - head) % sizeof(buffer));
  assert(tx.wroff == (int)next);
  dev.dmatx.nbytes = dev.dmatx.length + dev.dmatx.nlength;
  uart_xmitchars_done(&dev);
  assert(dev.xmit.tail == next && critical_depth == 0);
}

int main(void)
{
  check(2, 6, 9);   /* Contiguous first transfer. */
  check(14, 2, 5);  /* First transfer crosses the ring boundary. */
  check(12, 15, 2); /* Concurrent append crosses the boundary. */
  return 0;
}
